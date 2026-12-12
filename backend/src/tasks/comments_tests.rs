//! Comments without a homeserver: local comments, the thread root's format,
//! who is notified, a card's thread roots and its history.

use super::*;
use crate::db::pool::open_test_db;
use crate::tasks::shared::{apply_live, create_list, set_levels, Levels, StateEvent, CARD_EVENT};

const ANNA: &str = "@anna:example.com";
const BOB: &str = "@bob:example.com";
const CARD: &str = "abcdefghijklmnop";

fn local_task(conn: &Connection) -> String {
    let list = crate::tasks::store::create_local_list(conn, "Home", "blue").unwrap().unwrap();
    conn.execute("INSERT INTO tasks (id, list_id, uid, raw, title) VALUES ('t1', ?1, 'u1', '', 'Paint')", [list]).unwrap();
    "t1".into()
}

#[test]
fn local_comments_are_kept_in_order_and_checked() {
    let conn = open_test_db();
    let task = local_task(&conn);
    let a = add_local(&conn, &task, "  First  ", None).unwrap().unwrap();
    let b = add_local(&conn, &task, "Second\nline", Some("agent")).unwrap().unwrap();
    assert_eq!(a.body, "First");
    let all = local_comments(&conn, &task).unwrap();
    assert_eq!(all.iter().map(|c| c.body.as_str()).collect::<Vec<_>>(), ["First", "Second\nline"]);
    assert_eq!(all[1].via.as_deref(), Some("agent"));
    assert!(matches!(add_local(&conn, &task, "   ", None).unwrap(), Err(TaskError::Invalid(_))));
    assert!(matches!(add_local(&conn, &task, &"x".repeat(MAX_COMMENT_CHARS + 1), None).unwrap(), Err(TaskError::Invalid(_))));
    assert!(matches!(add_local(&conn, &task, "a\u{0007}b", None).unwrap(), Err(TaskError::Invalid(_))));
    assert!(matches!(add_local(&conn, "nope", "Hi", None).unwrap(), Err(TaskError::NotFound)));
    assert!(delete_local(&conn, &task, &a.id).unwrap());
    assert!(!delete_local(&conn, &task, &a.id).unwrap());
    assert_eq!(local_comments(&conn, &task).unwrap(), vec![b]);
    // They go with the task.
    conn.execute("DELETE FROM tasks WHERE id = ?1", [&task]).unwrap();
    assert!(local_comments(&conn, &task).unwrap().is_empty());
}

#[test]
fn the_thread_root_names_its_card_and_comments_are_found_by_it() {
    let root = root_content(CARD, "Fix <login>");
    assert_eq!(root["msgtype"], "m.notice");
    assert_eq!(root["body"], "Comments on \u{201c}Fix <login>\u{201d}");
    assert_eq!(root["formatted_body"], "Comments on <b>Fix &lt;login&gt;</b>");
    assert_eq!(root_card(&root).as_deref(), Some(CARD));
    // Another member's message: only a real card id counts.
    for bad in [json!({ROOT_KEY: {"card": "../x"}}), json!({ROOT_KEY: "abcdefghijklmnop"}), json!({"body": "hi"})] {
        assert_eq!(root_card(&bad), None, "{bad}");
    }
    let comment = json!({"body": "ok", "m.relates_to": {"rel_type": "m.thread", "event_id": "$root", "is_falling_back": true, "m.in_reply_to": {"event_id": "$root"}},
        "m.mentions": {"user_ids": [BOB, "nobody", 5]}});
    assert_eq!(thread_of(&comment).as_deref(), Some("$root"));
    assert_eq!(thread_of(&json!({"m.relates_to": {"rel_type": "m.replace", "event_id": "$x"}})), None);
    assert_eq!(mentions(&comment), vec![BOB.to_string()]);
}

#[test]
fn who_is_told_once_and_never_about_their_own() {
    let assignees = vec![BOB.to_string()];
    // A comment on Bob's card, by Anna: Bob is told; a mention wins (one notice).
    assert_eq!(comment_reason(BOB, ANNA, &[], &assignees, None), Some(Reason::Comment));
    assert_eq!(comment_reason(BOB, ANNA, &[BOB.to_string()], &assignees, None), Some(Reason::Mention));
    assert_eq!(comment_reason(BOB, ANNA, &[], &[], Some(BOB)), Some(Reason::Comment), "a card Bob made");
    assert_eq!(comment_reason(BOB, ANNA, &[], &[], Some(ANNA)), None, "not Bob's card");
    assert_eq!(comment_reason(BOB, BOB, &[BOB.to_string()], &assignees, None), None, "his own comment");
    assert!(newly_assigned(BOB, ANNA, &[], &assignees));
    assert!(!newly_assigned(BOB, ANNA, &assignees, &assignees), "already his");
    assert!(!newly_assigned(BOB, BOB, &[], &assignees), "he took it himself");

    let conn = open_test_db();
    assert!(first_notice(&conn, "$e1", 1_000).unwrap());
    assert!(!first_notice(&conn, "$e1", 2_000).unwrap(), "the same event again");
    assert!(first_notice(&conn, "$e1", 1_000 + 4 * 24 * 3600 * 1000).unwrap(), "forgotten after a few days");
}

fn board(conn: &Connection, level: i64) -> i64 {
    let list = create_list(conn, "main", "!board:example.com", BOB, "Board").unwrap().unwrap();
    set_levels(conn, list, &Levels { me: level, ..Levels::default() }, Some(2)).unwrap();
    list
}

fn card_event(id: &str, replaces: Option<&str>, content: Value) -> StateEvent {
    StateEvent { kind: CARD_EVENT.into(), state_key: CARD.into(), event_id: id.into(), sender: ANNA.into(), ts: 10, content, replaces: replaces.map(str::to_string) }
}

#[test]
fn a_cards_thread_roots_come_from_its_content_and_from_root_notices() {
    let conn = open_test_db();
    let list = board(&conn, 0);
    apply_live(&conn, list, &card_event("$c1", None, json!({"title": "Plan", "assignees": [BOB], "created_by": ANNA}))).unwrap();
    assert_eq!(roots(&conn, list, CARD).unwrap(), Vec::<String>::new());
    let p = card_people(&conn, list, CARD).unwrap().unwrap();
    assert_eq!((p.title.as_str(), p.assignees, p.created_by.as_deref()), ("Plan", vec![BOB.to_string()], Some(ANNA)));
    assert_eq!(card_at(&conn, &p.task_id).unwrap().map(|c| (c.card, c.me, c.title)), Some((CARD.to_string(), BOB.to_string(), "Plan".to_string())));

    // Bob starts the thread: the root goes into the card (pending until the echo).
    note_root(&conn, list, "$root1", CARD).unwrap();
    assert!(shared::set_card_thread(&conn, list, CARD, "$root1").unwrap());
    assert!(!shared::set_card_thread(&conn, list, CARD, "$other").unwrap(), "it has one");
    assert_eq!(shared::card_thread(&conn, list, CARD).unwrap().as_deref(), Some("$root1"));
    let queued: String = conn.query_row("SELECT patch_json FROM board_outbox WHERE kind = 'content'", [], |r| r.get(0)).unwrap();
    assert_eq!(serde_json::from_str::<Value>(&queued).unwrap(), json!({"thread": "$root1"}));

    // Anna started one at the same time and her write won: both roots stay the card's, hers first.
    apply_live(&conn, list, &card_event("$c2", Some("$c1"), json!({"title": "Plan", "thread": "$root2"}))).unwrap();
    conn.execute("DELETE FROM board_outbox", []).unwrap();
    assert_eq!(roots(&conn, list, CARD).unwrap(), vec!["$root2".to_string(), "$root1".to_string()]);
    assert_eq!(card_of_root(&conn, list, "$root1").unwrap().as_deref(), Some(CARD));
    assert_eq!(card_of_root(&conn, list, "$root2").unwrap().as_deref(), Some(CARD), "from the card's content");
    assert_eq!(card_of_root(&conn, list, "$nope").unwrap(), None);

    // Notifications per board, on by default.
    assert!(notify_enabled(&conn, list).unwrap());
    set_notify(&conn, list, false).unwrap();
    assert!(!notify_enabled(&conn, list).unwrap());
}

#[test]
fn a_viewer_comments_without_setting_the_root_in_the_card() {
    let conn = open_test_db();
    let list = board(&conn, 0);
    // Cards need 10 here; Bob has 0.
    conn.execute("UPDATE board_rooms SET card_level = 10 WHERE list_id = ?1", [list]).unwrap();
    conn.execute("UPDATE task_lists SET can_write = 0 WHERE id = ?1", [list]).unwrap();
    apply_live(&conn, list, &card_event("$c1", None, json!({"title": "Plan"}))).unwrap();
    assert!(!shared::set_card_thread(&conn, list, CARD, "$root1").unwrap());
    note_root(&conn, list, "$root1", CARD).unwrap();
    assert_eq!(roots(&conn, list, CARD).unwrap(), vec!["$root1".to_string()]);
}

fn step(id: &str, sender: &str, ts: i64, content: Value) -> Step {
    Step { event_id: id.into(), sender: sender.into(), ts, content }
}

#[test]
fn history_tells_who_changed_moved_and_assigned_a_card() {
    let b = Board::read(Some(r#"{"columns":[{"id":"todo","name":"","role":"todo"},{"id":"review","name":"Review"}]}"#));
    let content = [
        step("$c1", ANNA, 1, json!({"title": "Plan"})),
        step("$c2", BOB, 3, json!({"title": "Plan B", "assignees": [BOB]})),
        step("$c3", ANNA, 5, json!({"title": "Plan B", "assignees": [ANNA], "thread": "$r", "via": "agent"})),
        step("$c4", ANNA, 7, json!({})),
    ];
    let place = [step("$p1", ANNA, 1, json!({"column": "todo", "order": "a0"})), step("$p2", BOB, 4, json!({"column": "review", "order": "a0"})), step("$p3", BOB, 6, json!({"column": "review", "archived": true}))];
    let h = history(&content, true, &place, &b);
    let actions: Vec<(&str, &str)> = h.iter().map(|e| (e["action"].as_str().unwrap(), e["sender"].as_str().unwrap())).collect();
    assert_eq!(actions, [("created", ANNA), ("title", BOB), ("assigned", BOB), ("moved", BOB), ("assigned", ANNA), ("archived", BOB), ("deleted", ANNA)]);
    assert_eq!(h[1]["to"], "Plan B");
    assert_eq!((h[4]["added"].clone(), h[4]["removed"].clone()), (json!([ANNA]), json!([BOB])));
    assert_eq!((h[3]["from"].clone(), h[3]["to"].clone(), h[3]["from_name"].clone(), h[3]["to_name"].clone()), (json!("todo"), json!("review"), Value::Null, json!("Review")));
    // A cut chain: its first event is no "created".
    let h = history(&content[1..3], false, &[], &b);
    assert_eq!(h.iter().map(|e| e["action"].as_str().unwrap()).collect::<Vec<_>>(), ["assigned"]);
}

#[test]
fn root_notices_from_others_are_checked_and_capped() {
    let conn = open_test_db();
    let list = board(&conn, 0);
    conn.execute("UPDATE board_rooms SET card_level = 10 WHERE list_id = ?1", [list]).unwrap();
    // No such card yet: not taken.
    assert!(!accept_root(&conn, list, "$r0", CARD, 10, false).unwrap());
    apply_live(&conn, list, &card_event("$c1", None, json!({"title": "Plan", "thread": "$named"}))).unwrap();
    // A viewer's notice, and one that is itself in a thread: not taken.
    assert!(!accept_root(&conn, list, "$r1", CARD, 0, false).unwrap());
    assert!(!accept_root(&conn, list, "$r2", CARD, 10, true).unwrap());
    // A member's: the first two besides the named one are kept, no more.
    assert!(accept_root(&conn, list, "$r3", CARD, 10, false).unwrap());
    assert!(accept_root(&conn, list, "$r4", CARD, 50, false).unwrap());
    for i in 0..20 {
        assert!(!accept_root(&conn, list, &format!("$spam{i}"), CARD, 10, false).unwrap());
    }
    assert_eq!(roots(&conn, list, CARD).unwrap(), ["$named", "$r3", "$r4"]);
    let rows: i64 = conn.query_row("SELECT COUNT(*) FROM board_threads WHERE list_id = ?1", [list], |r| r.get(0)).unwrap();
    assert_eq!(rows, MAX_EXTRA_ROOTS as i64, "pruned");
    assert_eq!(card_of_root(&conn, list, "$spam3").unwrap(), None, "its comments go nowhere");
}

#[test]
fn comment_refetches_are_debounced_and_pushes_cooled_down() {
    let mut d = Debounce::new(2_000);
    assert_eq!(d.admit("u:1", 0), Gate::Now);
    assert_eq!(d.admit("u:1", 500), Gate::Later(1_500));
    assert_eq!(d.admit("u:1", 600), Gate::Skip);
    assert_eq!(d.admit("u:2", 600), Gate::Now, "per key");
    d.fired("u:1", 2_000);
    assert_eq!(d.admit("u:1", 2_100), Gate::Later(1_900));
    assert_eq!(d.admit("u:3", 10_000), Gate::Now);

    let mut c = Cooldown::new(60_000);
    assert!(c.allow("b:bob", 0));
    assert!(!c.allow("b:bob", 30_000));
    assert!(c.allow("b:carol", 30_000), "per sender");
    assert!(c.allow("b:bob", 60_000));
}
