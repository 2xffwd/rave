//! The activity log without a homeserver: entries from timeline events, the
//! cards they name, and the filters.

use super::*;
use crate::db::pool::open_test_db;
use crate::tasks::shared::{apply_live, create_list, StateEvent};

const ANNA: &str = "@anna:example.com";
const BOB: &str = "@bob:example.com";
const CARD: &str = "abcdefghijklmnop";
const GONE: &str = "qrstuvwxyzabcdef";

fn board() -> Board {
    Board::read(Some(r#"{"columns":[{"id":"todo","name":"","role":"todo"},{"id":"review","name":"Review"}]}"#))
}

fn state(kind: &str, id: &str, sender: &str, ts: i64, content: Value, prev: Option<Value>, replaces: Option<&str>) -> Value {
    let mut unsigned = json!({});
    if let Some(p) = prev {
        unsigned["prev_content"] = p;
    }
    if let Some(r) = replaces {
        unsigned["replaces_state"] = json!(r);
    }
    json!({ "type": kind, "state_key": CARD, "event_id": id, "sender": sender, "origin_server_ts": ts, "content": content, "unsigned": unsigned })
}

fn actions(es: &[Value]) -> Vec<(&str, &str)> {
    es.iter().map(|e| (e["action"].as_str().unwrap(), e["kind"].as_str().unwrap())).collect()
}

/// A board with a live card (thread `$root`) and a deleted one (thread `$old`).
fn cards() -> (Cards, String) {
    let conn = open_test_db();
    let list = create_list(&conn, "main", "!board:example.com", BOB, "Board").unwrap().unwrap();
    let ev = |key: &str, id: &str, content: Value| StateEvent {
        kind: CARD_EVENT.into(),
        state_key: key.into(),
        event_id: id.into(),
        sender: ANNA.into(),
        ts: 10,
        content,
        replaces: None,
    };
    apply_live(&conn, list, &ev(CARD, "$c1", json!({"title": "Plan", "thread": "$root"}))).unwrap();
    apply_live(&conn, list, &ev(GONE, "$g1", json!({"title": "Old"}))).unwrap();
    conn.execute("INSERT INTO board_threads (list_id, root_event, card_id) VALUES (?1, '$old', ?2)", params![list, GONE]).unwrap();
    apply_live(&conn, list, &StateEvent { replaces: Some("$g1".into()), ..ev(GONE, "$g2", json!({})) }).unwrap();
    let task: String = conn.query_row("SELECT task_id FROM board_cards WHERE card_id = ?1", [CARD], |r| r.get(0)).unwrap();
    let (b, me) = board_of(&conn, list).unwrap();
    assert!(!b.columns.is_empty());
    assert_eq!(me, BOB);
    (Cards::read(&conn, list).unwrap(), task)
}

#[test]
fn a_cards_content_events_tell_what_changed_newest_first() {
    let (cards, task) = cards();
    // The first content: made.
    let made = entries(&state(CARD_EVENT, "$c1", ANNA, 1, json!({"title": "Plan"}), None, None), None, &cards, &board(), BOB);
    assert_eq!(actions(&made), [("created", "created")]);
    assert_eq!((made[0]["card"].clone(), made[0]["task_id"].clone(), made[0]["title"].clone(), made[0]["own"].clone()), (json!(CARD), json!(task), json!("Plan"), json!(false)));
    // Several fields at once: one entry each, the assignment with who.
    let prev = json!({"title": "Plan"});
    let v = state(CARD_EVENT, "$c2", BOB, 2, json!({"title": "Plan B", "assignees": [BOB], "via": "agent"}), Some(prev.clone()), Some("$c1"));
    let es = entries(&v, prev_content(&v), &cards, &board(), BOB);
    assert_eq!(actions(&es), [("assigned", "assigned"), ("title", "edited")]);
    assert_eq!((es[0]["added"].clone(), es[0]["own"].clone(), es[0]["via"].clone()), (json!([BOB]), json!(true), json!("agent")));
    assert_eq!(es[1]["title"], "Plan B");
    // Deleted: the title it had.
    let v = state(CARD_EVENT, "$c3", ANNA, 3, json!({}), Some(json!({"title": "Plan B"})), Some("$c2"));
    let es = entries(&v, prev_content(&v), &cards, &board(), BOB);
    assert_eq!(actions(&es), [("deleted", "deleted")]);
    assert_eq!(es[0]["title"], "Plan B");
    // What it replaced unknown: nothing to tell.
    let v = state(CARD_EVENT, "$c4", ANNA, 4, json!({"title": "X"}), None, Some("$c3"));
    assert!(entries(&v, None, &cards, &board(), BOB).is_empty());
}

#[test]
fn place_events_tell_moves_and_archiving() {
    let (cards, _) = cards();
    let prev = json!({"column": "todo", "order": "a0"});
    let v = state(PLACE_EVENT, "$p2", ANNA, 5, json!({"column": "review", "order": "a0", "archived": true}), Some(prev), Some("$p1"));
    let es = entries(&v, prev_content(&v), &cards, &board(), BOB);
    assert_eq!(actions(&es), [("archived", "archived"), ("moved", "moved")]);
    assert_eq!((es[1]["to_name"].clone(), es[1]["title"].clone()), (json!("Review"), json!("Plan")));
    // A card's first place is no move.
    let v = state(PLACE_EVENT, "$p1", ANNA, 1, json!({"column": "todo"}), None, None);
    assert!(entries(&v, None, &cards, &board(), BOB).is_empty());
}

#[test]
fn comments_name_their_card_and_deleted_cards_have_no_task() {
    let (cards, task) = cards();
    let msg = |root: &str, body: &str| {
        json!({ "type": "m.room.message", "event_id": "$m", "sender": ANNA, "origin_server_ts": 9,
            "content": {"msgtype": "m.text", "body": body, "se.sensnology.rave.via": "agent", "m.relates_to": {"rel_type": "m.thread", "event_id": root}} })
    };
    let v = msg("$root", &format!("  {}  ", "x".repeat(PREVIEW_CHARS + 10)));
    assert!(wanted(&v));
    let es = entries(&v, None, &cards, &board(), BOB);
    assert_eq!(actions(&es), [("comment", "comment")]);
    assert_eq!((es[0]["task_id"].clone(), es[0]["title"].clone(), es[0]["via"].clone()), (json!(task), json!("Plan"), json!("agent")));
    assert!(es[0]["body"].as_str().unwrap().chars().count() <= PREVIEW_CHARS + 1);
    // On a deleted card: shown, without a task to open.
    let es = entries(&msg("$old", "hi"), None, &cards, &board(), BOB);
    assert_eq!((es[0]["card"].clone(), es[0]["task_id"].clone(), es[0]["title"].clone()), (json!(GONE), Value::Null, Value::Null));
    // A thread of no card, a plain message, an edit: not in the log.
    assert!(entries(&msg("$elsewhere", "hi"), None, &cards, &board(), BOB).is_empty());
    let plain = json!({ "type": "m.room.message", "event_id": "$n", "sender": ANNA, "content": {"body": "hi"} });
    assert!(!wanted(&plain));
    assert!(entries(&plain, None, &cards, &board(), BOB).is_empty());
    // Not decrypted yet: its thread is in the clear.
    let utd = json!({ "type": "m.room.encrypted", "event_id": "$e", "sender": BOB, "origin_server_ts": 9, "content": {"m.relates_to": {"rel_type": "m.thread", "event_id": "$root"}} });
    let es = entries(&utd, None, &cards, &board(), BOB);
    assert_eq!((es[0]["utd"].clone(), es[0]["own"].clone()), (json!(true), json!(true)));
    // Another state event, a card id that is not one: nothing.
    let mut bad = state(CARD_EVENT, "$x", ANNA, 1, json!({"title": "X"}), None, None);
    bad["state_key"] = json!("../x");
    assert!(!wanted(&bad));
    assert!(entries(&bad, None, &cards, &board(), BOB).is_empty());
}

#[test]
fn filters_by_kind_and_person() {
    assert_eq!(KINDS.map(kind), KINDS);
    assert_eq!((kind("restored"), kind("due"), kind("labels")), ("archived", "edited", "edited"));
    let f = Filter::parse(Some("moved, comment,moved"), Some(ANNA)).unwrap();
    assert_eq!(f, Filter { kinds: vec!["moved", "comment"], sender: Some(ANNA.into()) });
    let e = |kind: &str, sender: &str| json!({"kind": kind, "sender": sender});
    assert!(f.keeps(&e("moved", ANNA)));
    assert!(!f.keeps(&e("moved", BOB)));
    assert!(!f.keeps(&e("edited", ANNA)));
    assert!(Filter::default().keeps(&e("edited", BOB)));
    assert_eq!(Filter::parse(Some(""), Some(" ")).unwrap(), Filter::default());
    assert!(Filter::parse(Some("moved,nope"), None).is_err());
    assert!(Filter::parse(None, Some("anna")).is_err());
}
