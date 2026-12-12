//! Changes since the user last looked, fed by events as a board room would
//! send them (no homeserver).

use serde_json::json;

use super::*;
use crate::db::pool::open_test_db;
use crate::tasks::board;
use crate::tasks::shared::{self, apply_full, apply_live, create_list, due_jobs, initial_board, set_levels, Job, Levels, BOARD_EVENT};
use crate::tasks::vtodo::Patch;

const ROOM: &str = "!board:example.com";
const ANNA: &str = "@anna:example.com";
const BO: &str = "@bo:example.com";
const CARD: &str = "aaaaaaaaaaaaaaaa";

/// Anna's Rave with the board in it.
struct Anna {
    conn: rusqlite::Connection,
    list: i64,
    n: i64,
}

impl Anna {
    fn new() -> Anna {
        let conn = open_test_db();
        let list = create_list(&conn, "main", ROOM, ANNA, "Board").unwrap().unwrap();
        set_levels(&conn, list, &Levels { me: 100, ..Levels::default() }, Some(2)).unwrap();
        let mut a = Anna { conn, list, n: 0 };
        a.see(BO, BOARD_EVENT, "", initial_board("Board", None));
        a
    }

    fn event(&mut self, sender: &str, kind: &str, key: &str, content: Value) -> StateEvent {
        self.n += 1;
        StateEvent { kind: kind.into(), state_key: key.into(), event_id: format!("$e{}", self.n), sender: sender.into(), ts: 1_000 + self.n, content, replaces: None }
    }

    fn see(&mut self, sender: &str, kind: &str, key: &str, content: Value) {
        let ev = self.event(sender, kind, key, content);
        apply_live(&self.conn, self.list, &ev).unwrap();
    }

    fn change(&self) -> Option<CardChange> {
        let b = board::load(&self.conn, self.list).unwrap().unwrap();
        b.cards.into_iter().find(|c| c.task.title.starts_with("Plan")).and_then(|c| c.task.change)
    }

    fn task(&self) -> String {
        self.conn.query_row("SELECT task_id FROM board_cards WHERE card_id = ?1", [CARD], |r| r.get(0)).unwrap()
    }

    fn count(&self) -> i64 {
        changed_count(&self.conn, self.list).unwrap()
    }

    /// What Anna's writer sends now (the state events' contents), each
    /// echoed back by the room.
    fn flush(&mut self) -> Vec<Value> {
        let (jobs, _) = due_jobs(&self.conn, self.list, i64::MAX / 2).unwrap();
        let mut sent = Vec::new();
        for j in jobs {
            if let Job::State { entry, event_type, state_key, content, sent_on, base, taken } = j {
                let ev = self.event(ANNA, event_type, &state_key, content.clone());
                shared::state_sent(&self.conn, entry, &ev.event_id, sent_on.as_deref(), &base, &taken, 0).unwrap();
                apply_live(&self.conn, self.list, &ev).unwrap();
                sent.push(content);
            }
        }
        sent
    }
}

fn card(title: &str, assignees: &[&str]) -> Value {
    json!({ "title": title, "assignees": assignees, "created_by": BO, "number": 1 })
}

fn place(column: &str) -> Value {
    json!({ "column": column, "order": "a0", "archived": false })
}

#[test]
fn others_changes_are_marked_until_seen() {
    let mut a = Anna::new();
    a.see(BO, CARD_EVENT, CARD, card("Plan", &[]));
    a.see(BO, PLACE_EVENT, CARD, place("todo"));
    let c = a.change().expect("a new card");
    assert!(c.new && !c.edited && c.moved_from.is_none(), "{c:?}");
    assert_eq!((c.by.as_str(), c.agent), (BO, false));
    assert_eq!(a.count(), 1);
    let lists = crate::tasks::store::lists(&a.conn).unwrap();
    assert_eq!(lists.iter().find(|l| l.id == a.list).unwrap().shared.as_ref().unwrap().changed, 1);

    // Opening it: seen.
    assert_eq!(card_seen(&a.conn, &a.task()).unwrap(), Some(a.list));
    assert_eq!(card_seen(&a.conn, &a.task()).unwrap(), None, "nothing left to see");
    assert!(a.change().is_none() && a.count() == 0);

    // Moved twice: from where Anna last saw it; back there: no move.
    a.see(BO, PLACE_EVENT, CARD, place("doing"));
    a.see(BO, PLACE_EVENT, CARD, place("done"));
    assert_eq!(a.change().unwrap().moved_from.as_deref(), Some("todo"));
    a.see(BO, PLACE_EVENT, CARD, place("todo"));
    assert!(a.change().is_none());

    // Assigned to Anna, then the title: both shown.
    a.see(BO, CARD_EVENT, CARD, card("Plan", &[ANNA]));
    a.see(BO, CARD_EVENT, CARD, card("Plan B", &[ANNA]));
    let c = a.change().unwrap();
    assert!(c.assigned && c.edited && !c.new, "{c:?}");
    // A renumbering or the thread root is no edit.
    card_seen(&a.conn, &a.task()).unwrap();
    a.see(BO, CARD_EVENT, CARD, json!({ "title": "Plan B", "assignees": [ANNA], "created_by": BO, "number": 7, "thread": "$root" }));
    assert!(a.change().is_none());

    // Anna's own changes are not news.
    a.see(ANNA, CARD_EVENT, CARD, card("Plan C", &[ANNA]));
    a.see(ANNA, PLACE_EVENT, CARD, place("done"));
    assert!(a.change().is_none());

    // Archived: not counted; deleted: gone.
    a.see(BO, CARD_EVENT, CARD, card("Plan D", &[ANNA]));
    assert_eq!(a.count(), 1);
    a.see(BO, PLACE_EVENT, CARD, json!({ "column": "done", "order": "a0", "archived": true }));
    assert_eq!(a.count(), 0);
    a.see(BO, CARD_EVENT, CARD, json!({}));
    let rows: i64 = a.conn.query_row("SELECT COUNT(*) FROM board_changes", [], |r| r.get(0)).unwrap();
    assert_eq!(rows, 0);
}

#[test]
fn mark_all_as_seen_clears_the_board_and_sets_seen_at() {
    let mut a = Anna::new();
    a.see(BO, CARD_EVENT, CARD, card("Plan", &[]));
    a.see(BO, PLACE_EVENT, CARD, place("todo"));
    assert_eq!(a.count(), 1);
    assert!(board_seen(&a.conn, a.list).unwrap());
    assert_eq!(a.count(), 0);
    assert!(seen_at(&a.conn, a.list).unwrap() > 1_000);
    // Not a shared board.
    let local = crate::tasks::store::ensure_default_list(&a.conn).unwrap();
    assert!(!board_seen(&a.conn, local).unwrap());
}

#[test]
fn an_agents_changes_with_the_users_account_count_as_someone_elses() {
    let mut a = Anna::new();
    a.see(BO, CARD_EVENT, CARD, card("Plan", &[]));
    a.see(BO, PLACE_EVENT, CARD, place("todo"));
    card_seen(&a.conn, &a.task()).unwrap();
    let task = a.task();

    // The agent edits and moves it: marked as an agent's.
    {
        let _agent = crate::db::pool::AgentHere::set(true);
        shared::update_card(&a.conn, &task, &Patch { title: Some("Plan by agent".into()), ..Patch::default() }).unwrap().unwrap();
        shared::move_card(&a.conn, &task, "doing", &board::Spot::default()).unwrap().unwrap();
    }
    let sent = a.flush();
    assert_eq!(sent.len(), 2, "{sent:?}");
    assert!(sent.iter().all(|c| c[VIA_KEY] == "agent"), "{sent:?}");
    let c = a.change().unwrap();
    assert!(c.edited && c.agent && c.by == ANNA && c.moved_from.as_deref() == Some("todo"), "{c:?}");

    // Anna herself: her change drops the mark and is not news.
    card_seen(&a.conn, &task).unwrap();
    shared::update_card(&a.conn, &task, &Patch { title: Some("Plan by Anna".into()), ..Patch::default() }).unwrap().unwrap();
    let sent = a.flush();
    assert!(!sent.is_empty() && sent.iter().all(|c| c.get(VIA_KEY).is_none()), "{sent:?}");
    assert!(a.change().is_none());
}

#[test]
fn comments_by_others_and_agents_are_counted_once() {
    let mut a = Anna::new();
    a.see(BO, CARD_EVENT, CARD, card("Plan", &[]));
    a.see(BO, PLACE_EVENT, CARD, place("todo"));
    card_seen(&a.conn, &a.task()).unwrap();
    let now = chrono::Utc::now().timestamp_millis();
    let c = |id: &'static str, sender: &'static str, agent: bool, ts: i64, live: bool| Comment { event_id: id, sender, agent, ts, live };
    assert!(note_comment(&a.conn, a.list, CARD, c("$c1", BO, false, now, true)).unwrap());
    assert!(!note_comment(&a.conn, a.list, CARD, c("$c1", BO, false, now, true)).unwrap(), "the same event again");
    assert!(!note_comment(&a.conn, a.list, CARD, c("$c2", ANNA, false, now, true)).unwrap(), "her own");
    assert!(note_comment(&a.conn, a.list, CARD, c("$c3", ANNA, true, now, true)).unwrap(), "her agent's");
    // Brought late: only when newer than the board's seen_at.
    let seen = seen_at(&a.conn, a.list).unwrap();
    assert!(!note_comment(&a.conn, a.list, CARD, c("$old", BO, false, seen - 1, false)).unwrap());
    assert!(note_comment(&a.conn, a.list, CARD, c("$late", BO, false, seen + 1, false)).unwrap());
    let ch = a.change().unwrap();
    assert_eq!(ch.comments, 3);
    assert!(!ch.new && !ch.edited);
    // A deleted comment is no news.
    assert!(forget_event(&a.conn, a.list, "$c1").unwrap());
    assert_eq!(a.change().unwrap().comments, 2);
    // At most MAX_COMMENTS per card.
    let ids: Vec<String> = (0..MAX_COMMENTS + 5).map(|i| format!("$m{i}")).collect();
    for id in &ids {
        note_comment(&a.conn, a.list, CARD, Comment { event_id: id, sender: BO, agent: false, ts: now, live: true }).unwrap();
    }
    assert_eq!(a.change().unwrap().comments, MAX_COMMENTS);
}

#[test]
fn a_boards_first_read_is_no_news_a_later_one_is() {
    let conn = open_test_db();
    let list = create_list(&conn, "main", ROOM, ANNA, "Board").unwrap().unwrap();
    let ev = |id: &str, kind: &str, content: Value| StateEvent {
        kind: kind.into(),
        state_key: if kind == BOARD_EVENT { String::new() } else { CARD.into() },
        event_id: id.into(),
        sender: BO.into(),
        ts: 5,
        content,
        replaces: None,
    };
    let first = [ev("$b", BOARD_EVENT, initial_board("Board", None)), ev("$c", CARD_EVENT, card("Plan", &[])), ev("$p", PLACE_EVENT, place("todo"))];
    apply_full(&conn, list, &first, 10).unwrap();
    assert_eq!(changed_count(&conn, list).unwrap(), 0);
    let again = [ev("$b", BOARD_EVENT, initial_board("Board", None)), ev("$c", CARD_EVENT, card("Plan", &[])), ev("$p2", PLACE_EVENT, place("done"))];
    apply_full(&conn, list, &again, 20).unwrap();
    assert_eq!(changed_count(&conn, list).unwrap(), 1);
}

#[test]
fn a_visit_returns_the_one_before_from_any_device() {
    let a = Anna::new();
    // First visit: none before.
    assert_eq!(visit(&a.conn, a.list, 10_000).unwrap(), Some(None));
    // Another device later: the first one's.
    assert_eq!(visit(&a.conn, a.list, 20_000).unwrap(), Some(Some(10_000)));
    // A visit noted with an earlier time never moves it back.
    assert_eq!(visit(&a.conn, a.list, 15_000).unwrap(), Some(Some(20_000)));
    assert_eq!(visit(&a.conn, a.list, 30_000).unwrap(), Some(Some(20_000)));
    // Not *Mark all as seen*: seen_at is its own.
    let seen = seen_at(&a.conn, a.list).unwrap();
    assert!(board_seen(&a.conn, a.list).unwrap());
    assert!(seen_at(&a.conn, a.list).unwrap() >= seen);
    assert_eq!(visit(&a.conn, a.list, 40_000).unwrap(), Some(Some(30_000)));
    // Not a shared board.
    let local = crate::tasks::store::ensure_default_list(&a.conn).unwrap();
    assert_eq!(visit(&a.conn, local, 50_000).unwrap(), None);
}
