//! Shared boards without a homeserver: the card format read from hostile
//! content, roles, and two users' projections fed by a stand-in for the
//! room (concurrent edits, a clash, moves, a gap, redaction, leaving).

use std::collections::HashMap;

use super::*;
use crate::db::pool::open_test_db;

const ROOM: &str = "!board:example.com";
const ANNA: &str = "@anna:example.com";
const BO: &str = "@bo:example.com";
const FAR: i64 = i64::MAX / 2;

#[test]
fn cards_are_read_from_untrusted_content() {
    let ok = read_card(&json!({"title": " Plan ", "notes": "a\n- [ ] b", "due": {"date": "2027-02-01"}, "priority": 5, "labels": ["docs"], "x-other": {"kept": true}}));
    let CardRead::Card(f) = ok else { panic!("{ok:?}") };
    assert_eq!((f.title.as_str(), f.priority, f.labels.as_slice()), ("Plan", 5, ["docs".to_string()].as_slice()));
    assert_eq!(f.due, Some(DueInput { value: "2027-02-01".into(), all_day: true, zone: None }));
    assert!(matches!(read_card(&json!({"title": "T", "due": {"at": "2027-02-01T14:00:00", "tz": "Europe/Stockholm"}})), CardRead::Card(c) if c.due.as_ref().unwrap().zone.as_deref() == Some("Europe/Stockholm")));
    // Deleted: {} (also what a redaction leaves).
    assert_eq!(read_card(&json!({})), CardRead::Deleted);
    // Wrong types, over the limits, control characters: not shown.
    for bad in [
        json!("text"),
        json!({"title": 5}),
        json!({"title": "x".repeat(MAX_TITLE_CHARS + 1)}),
        json!({"title": "a\u{0007}b"}),
        json!({"title": "T", "notes": "n".repeat(MAX_NOTES_CHARS + 1)}),
        json!({"title": "T", "due": {"date": "tomorrow"}}),
        json!({"title": "T", "priority": 12}),
        json!({"title": "T", "labels": (0..=MAX_CARD_ITEMS).map(|i| i.to_string()).collect::<Vec<_>>()}),
        json!({"title": "T", "assignees": [1]}),
        json!({"title": "T", "x": "y".repeat(MAX_CARD_BYTES)}),
    ] {
        assert_eq!(read_card(&bad), CardRead::Unreadable, "{bad}");
    }
}

#[test]
fn task_changes_become_card_fields_and_merge_per_field() {
    let p = Patch {
        title: Some(" New ".into()),
        notes: Some("".into()),
        due: Some(Some(DueInput { value: "2027-03-01T09:30".into(), all_day: false, zone: Some("Europe/Stockholm".into()) })),
        priority: Some(0),
        ..Patch::default()
    };
    let c = content_patch(&p);
    assert_eq!(Value::Object(c.clone()), json!({"title": "New", "notes": null, "due": {"at": "2027-03-01T09:30:00", "tz": "Europe/Stockholm"}, "priority": null}));
    let base = json!({"title": "Old", "notes": "n", "priority": 5, "x-future": 1, "via": "agent"}).as_object().cloned().unwrap();
    let after = apply_patch(&base, &c);
    assert_eq!(Value::Object(after), json!({"title": "New", "due": {"at": "2027-03-01T09:30:00", "tz": "Europe/Stockholm"}, "x-future": 1}), "unknown keys kept, the agent mark dropped");
    // Someone else changed the notes: no clash for a title change; a title they changed too: a clash.
    let fresh = json!({"title": "Old", "notes": "theirs"}).as_object().cloned().unwrap();
    let title = json!({"title": "Mine"}).as_object().cloned().unwrap();
    assert!(!clashes(&base, &fresh, &title));
    let fresh = json!({"title": "Theirs"}).as_object().cloned().unwrap();
    assert!(clashes(&base, &fresh, &title));
    assert!(!clashes(&base, &json!({"title": "Mine"}).as_object().cloned().unwrap(), &title), "the same change twice is no clash");
}

#[test]
fn roles_follow_power_levels() {
    let l = Levels { me: 0, card: 0, manage: 50, invite: 0, kick: 50, roles: 100, users_default: 0 };
    assert_eq!((role(100, &l), role(50, &l), role(0, &l)), ("owner", "manager", "member"));
    assert_eq!(role(i64::MAX, &l), "owner", "a creator in room version 12");
    // A viewer: the card events and members' default go up to 10, members stay members.
    let pl = json!({"users": {ANNA: 100, BO: 0}, "users_default": 0, "events": {CARD_EVENT: 0, PLACE_EVENT: 0}});
    let v = with_role(&pl, "@cy:example.com", "viewer").unwrap();
    assert_eq!(v["events"][CARD_EVENT], json!(10));
    assert_eq!(v["users_default"], json!(10));
    assert_eq!((v["users"][ANNA].clone(), v["users"][BO].clone(), v["users"]["@cy:example.com"].clone()), (json!(100), json!(10), json!(0)));
    let l = Levels { card: 10, users_default: 10, ..l };
    assert_eq!((role(0, &l), role(10, &l)), ("viewer", "member"));
    let m = with_role(&v, "@cy:example.com", "member").unwrap();
    assert!(m["users"].get("@cy:example.com").is_none(), "back to the default");
    let o = with_role(&m, BO, "manager").unwrap();
    assert_eq!(o["users"][BO], json!(50));
    assert!(with_role(&pl, BO, "admin").is_none());
    assert_eq!(initial_power_levels()["events"][BOARD_EVENT], json!(MANAGER));
}

#[test]
fn levels_and_members_come_from_the_state_read() {
    let member = |u: &str, m: &str| json!({"type": "m.room.member", "state_key": u, "sender": u, "content": {"membership": m}});
    let pl = |c: Value| json!({"type": "m.room.power_levels", "state_key": "", "sender": ANNA, "content": c});
    let create = |v: &str| json!({"type": "m.room.create", "state_key": "", "sender": ANNA, "content": {"room_version": v, "type": ROOM_TYPE}});
    let mut levels = initial_power_levels();
    levels["users"] = json!({ANNA: 100});
    let state = vec![create("10"), pl(levels.clone()), member(ANNA, "join"), member(BO, "invite")];
    let (l, members) = levels_from_state(&state, ANNA).unwrap();
    assert_eq!((role(l.me, &l), members), ("owner", 1), "the creator, the invite not counted");
    assert_eq!(l, Levels { me: 100, card: 0, manage: MANAGER, invite: 0, kick: MANAGER, roles: OWNER, users_default: 0 });
    let (l, _) = levels_from_state(&state, BO).unwrap();
    assert_eq!(role(l.me, &l), "member");
    // Room version 12: the creator is above every level, without a users entry.
    levels["users"] = json!({});
    let v12 = vec![create("12"), pl(levels), member(ANNA, "join"), member(BO, "join")];
    let (l, members) = levels_from_state(&v12, ANNA).unwrap();
    assert_eq!((l.me, role(l.me, &l), members), (i64::MAX, "owner", 2));
    // Old room versions may give levels as strings; missing keys take the spec's defaults.
    let old = vec![create("1"), pl(json!({"users": {BO: "50"}, "events": {BOARD_EVENT: "50"}}))];
    let (l, members) = levels_from_state(&old, BO).unwrap();
    assert_eq!((l.me, l.manage, l.kick, l.card, members), (50, 50, 50, 50, 0));
    assert!(levels_from_state(&[create("10"), member(ANNA, "join")], ANNA).is_none());
}

#[test]
fn a_list_for_a_room_made_while_another_connection_writes() {
    // The request that made the room and the board worker reach
    // create_list together on two connections: the second waits for the
    // first and finds its list (no "database is locked", no second list).
    let tmp = tempfile::tempdir().unwrap();
    crate::auth::user_data::provision_user_data(tmp.path().to_str().unwrap(), "abc").unwrap();
    let path = tmp.path().join("abc").join("db.sqlite");
    let open = || {
        let c = Connection::open(&path).unwrap();
        c.execute_batch("PRAGMA journal_mode=WAL; PRAGMA foreign_keys=ON;").unwrap();
        c
    };
    let (a, b) = (open(), open());
    // b has read before (an older snapshot would make a deferred write fail).
    assert_eq!(count(&b).unwrap(), 0);
    let tx = write_tx(&a).unwrap();
    let first = insert_list(&tx, "main", ROOM, ANNA, "Plan").unwrap();
    let other = std::thread::spawn(move || create_list(&b, "main", ROOM, ANNA, "Plan"));
    std::thread::sleep(std::time::Duration::from_millis(200));
    tx.commit().unwrap();
    assert_eq!(other.join().unwrap(), Ok(Some(first)));
    assert_eq!(count(&a).unwrap(), 1);
}

#[test]
fn notices_group_changes_by_card() {
    let ch = |card: &str, action: &str, title: &str, from: Option<&str>, to: Option<&str>| Change {
        card: card.into(),
        action: action.into(),
        from: from.map(str::to_string),
        to: to.map(str::to_string),
        title: title.into(),
        from_name: from.map(|f| f.to_uppercase()),
        to_name: to.map(|t| t.to_uppercase()),
    };
    let one = notice_content(&[ch("aaaaaaaaaaaaaaaa", "moved", "Plan <b>", Some("todo"), Some("doing"))]).unwrap();
    assert_eq!(one["msgtype"], "m.notice");
    assert_eq!(one["body"], "Moved \u{201c}Plan <b>\u{201d} from TODO to DOING");
    assert_eq!(one["formatted_body"], "Moved <b>Plan &lt;b&gt;</b> from TODO to DOING");
    assert_eq!(one[CHANGE_KEY], json!([{"card": "aaaaaaaaaaaaaaaa", "action": "moved", "from": "todo", "to": "doing"}]));
    // Made then moved: told as made, in its last column; moved back and forth: nothing; made and deleted: nothing.
    let many = notice_content(&[
        ch("aaaaaaaaaaaaaaaa", "created", "A", None, Some("todo")),
        ch("aaaaaaaaaaaaaaaa", "moved", "A", Some("todo"), Some("doing")),
        ch("bbbbbbbbbbbbbbbb", "moved", "B", Some("todo"), Some("doing")),
        ch("bbbbbbbbbbbbbbbb", "moved", "B", Some("doing"), Some("todo")),
        ch("cccccccccccccccc", "created", "C", None, Some("todo")),
        ch("cccccccccccccccc", "deleted", "C", None, None),
        ch("dddddddddddddddd", "done", "D", Some("doing"), Some("done")),
    ])
    .unwrap();
    assert_eq!(many["body"], "2 changes on the board:\n- Added \u{201c}A\u{201d} to DOING\n- Finished \u{201c}D\u{201d}");
    assert!(notice_content(&[ch("bbbbbbbbbbbbbbbb", "moved", "B", Some("todo"), Some("todo"))]).is_none());
}

/// A stand-in for the room: state by (type, key), events numbered.
#[derive(Default)]
struct Room {
    n: u32,
    state: HashMap<(String, String), (String, Value)>,
}

impl Room {
    fn put(&mut self, sender: &str, kind: &str, key: &str, content: Value) -> StateEvent {
        self.n += 1;
        let id = format!("$e{}", self.n);
        let replaces = self.state.get(&(kind.into(), key.into())).map(|x| x.0.clone());
        self.state.insert((kind.into(), key.into()), (id.clone(), content.clone()));
        // Server times after the claims made now (a claim on this server counts until an event newer than it).
        StateEvent { kind: kind.into(), state_key: key.into(), event_id: id, sender: sender.into(), ts: now_ms() + i64::from(self.n), content, replaces }
    }

    /// Everything a user's writer would send now; their events in order.
    fn flush(&mut self, u: &User) -> (Vec<StateEvent>, Vec<Value>, Vec<String>) {
        let (jobs, conflicts) = due_jobs(&u.conn, u.list, FAR).unwrap();
        let (mut evs, mut notices) = (Vec::new(), Vec::new());
        for j in jobs {
            match j {
                Job::State { entry, event_type, state_key, content, sent_on, base, taken } => {
                    let ev = self.put(u.me, event_type, &state_key, content);
                    state_sent(&u.conn, entry, &ev.event_id, sent_on.as_deref(), &base, &taken, 0).unwrap();
                    evs.push(ev);
                }
                Job::Notice { entries, content } => {
                    notice_sent(&u.conn, u.list, &entries, 0).unwrap();
                    notices.push(content);
                }
            }
        }
        (evs, notices, conflicts)
    }

    fn full(&self) -> Vec<StateEvent> {
        self.state
            .iter()
            .map(|((k, s), (id, c))| StateEvent { kind: k.clone(), state_key: s.clone(), event_id: id.clone(), sender: ANNA.into(), ts: 1, content: c.clone(), replaces: None })
            .collect()
    }
}

struct User {
    conn: rusqlite::Connection,
    list: i64,
    me: &'static str,
}

impl User {
    fn new(me: &'static str, level: i64) -> User {
        User::on(ROOM, me, level)
    }

    /// A user whose Rave knows the room by `room` (two Rave servers in one
    /// test process: a claim on one is not seen by the other until the echo).
    fn on(room: &str, me: &'static str, level: i64) -> User {
        let conn = open_test_db();
        let list = create_list(&conn, "main", room, me, "Board").unwrap().unwrap();
        set_levels(&conn, list, &Levels { me: level, ..Levels::default() }, Some(2)).unwrap();
        User { conn, list, me }
    }

    fn see(&self, evs: &[StateEvent]) -> Outcome {
        let mut all = Outcome::default();
        for e in evs {
            let o = apply_live(&self.conn, self.list, e).unwrap();
            all.gap |= o.gap;
            all.send |= o.send;
            all.conflicts.extend(o.conflicts);
            all.moves.extend(o.moves);
        }
        all
    }

    fn board(&self) -> board::BoardView {
        board::load(&self.conn, self.list).unwrap().unwrap()
    }

    fn card(&self, title: &str) -> board::Card {
        self.board().cards.into_iter().find(|c| c.task.title == title).unwrap_or_else(|| panic!("no card {title}"))
    }

    fn outbox(&self) -> i64 {
        self.conn.query_row("SELECT COUNT(*) FROM board_outbox WHERE kind != 'notice'", [], |r| r.get(0)).unwrap()
    }
}

fn both(a: &User, b: &User, evs: &[StateEvent]) -> (Outcome, Outcome) {
    (a.see(evs), b.see(evs))
}

fn title(t: &str) -> Patch {
    Patch { title: Some(t.into()), ..Patch::default() }
}

/// Anna makes the board; Bo joins and reads its state.
fn board_of_two() -> (Room, User, User) {
    let mut room = Room::default();
    let (anna, bo) = (User::new(ANNA, 100), User::new(BO, 0));
    let ev = room.put(ANNA, BOARD_EVENT, "", initial_board("Release", None));
    anna.see(&[ev]);
    apply_full(&bo.conn, bo.list, &room.full(), 5).unwrap();
    (room, anna, bo)
}

#[test]
fn two_users_share_cards_moves_and_edits() {
    let (mut room, anna, bo) = board_of_two();
    assert_eq!(store::list(&bo.conn, bo.list).unwrap().unwrap().name, "Release", "the board's title names the list");

    // Anna adds a card: shown at once (pending), in the room after the writer ran.
    let id = create_card(&anna.conn, anna.list, &Patch { reminder_minutes: Some(Some(30)), due: Some(Some(DueInput { value: "2027-02-01".into(), all_day: true, zone: None })), ..title("Plan") }, None).unwrap().unwrap();
    assert!(anna.card("Plan").pending);
    let (evs, notices, _) = room.flush(&anna);
    assert_eq!(evs.iter().map(|e| e.kind.as_str()).collect::<Vec<_>>(), [CARD_EVENT, PLACE_EVENT]);
    assert_eq!(evs[0].content["created_by"], ANNA);
    assert!(evs[0].content.as_object().unwrap().keys().all(|k| ["title", "due", "created_by", "created_ts", "number"].contains(&k.as_str())), "the reminder stays with Anna: {}", evs[0].content);
    assert_eq!(notices[0]["body"], "Added \u{201c}Plan\u{201d} to To do");
    both(&anna, &bo, &evs);
    assert_eq!(anna.outbox(), 0, "the echo confirmed it");
    assert!(!anna.card("Plan").pending);
    assert_eq!(anna.card("Plan").task.id, id);
    assert_eq!(anna.card("Plan").task.reminder_minutes, Some(30));
    let on_bo = bo.card("Plan");
    assert_eq!((on_bo.column.as_str(), on_bo.task.due.as_deref(), on_bo.task.reminder_minutes), ("todo", Some("2027-02-01"), None));

    // Bo moves it to Done: done for Anna too.
    move_card(&bo.conn, &on_bo.task.id, "done", &Spot::default()).unwrap().unwrap();
    let (evs, notices, _) = room.flush(&bo);
    assert_eq!(notices[0]["body"], "Finished \u{201c}Plan\u{201d}");
    both(&anna, &bo, &evs);
    let c = anna.card("Plan");
    assert!(c.task.completed && c.column == "done");

    // At the same time Anna changes the title and Bo the notes: both stay.
    let bo_id = bo.card("Plan").task.id;
    crate::tasks::shared::update_card(&anna.conn, &id, &title("Plan v2")).unwrap().unwrap();
    crate::tasks::shared::update_card(&bo.conn, &bo_id, &Patch { notes: Some("Details".into()), ..Patch::default() }).unwrap().unwrap();
    let (a_evs, _, _) = room.flush(&anna);
    let (b_evs, _, _) = room.flush(&bo);
    both(&anna, &bo, &a_evs);
    let (_, ob) = both(&anna, &bo, &b_evs);
    assert!(ob.send && ob.conflicts.is_empty(), "{ob:?}");
    let (b_evs, _, _) = room.flush(&bo);
    assert_eq!(b_evs.len(), 1);
    both(&anna, &bo, &b_evs);
    for u in [&anna, &bo] {
        let c = u.card("Plan v2");
        assert_eq!(c.task.notes, "Details");
        assert_eq!(u.outbox(), 0);
    }

    // Both change the title: Anna's came first and stays; Bo is told.
    crate::tasks::shared::update_card(&anna.conn, &id, &title("Anna's")).unwrap().unwrap();
    crate::tasks::shared::update_card(&bo.conn, &bo_id, &title("Bo's")).unwrap().unwrap();
    let (a_evs, _, _) = room.flush(&anna);
    let (b_evs, _, _) = room.flush(&bo);
    both(&anna, &bo, &a_evs);
    let (_, ob) = both(&anna, &bo, &b_evs);
    assert_eq!(ob.conflicts.len(), 1);
    let (b_evs, _, _) = room.flush(&bo);
    both(&anna, &bo, &b_evs);
    assert_eq!(anna.card("Anna's").task.notes, "Details");
    assert_eq!(bo.card("Anna's").task.id, bo_id);

    // A change Bo made on a card Anna changed meanwhile, both on the title,
    // found before sending: dropped and reported.
    crate::tasks::shared::update_card(&anna.conn, &id, &title("A3")).unwrap().unwrap();
    let (a_evs, _, _) = room.flush(&anna);
    crate::tasks::shared::update_card(&bo.conn, &bo_id, &title("B3")).unwrap().unwrap();
    both(&anna, &bo, &a_evs);
    let (b_evs, _, conflicts) = room.flush(&bo);
    assert!(b_evs.is_empty() && conflicts.len() == 1);
    assert_eq!(bo.card("A3").task.id, bo_id);
}

#[test]
fn deletes_redactions_gaps_and_hostile_cards() {
    let (mut room, anna, bo) = board_of_two();
    create_card(&anna.conn, anna.list, &title("Keep"), None).unwrap().unwrap();
    let gone = create_card(&anna.conn, anna.list, &title("Gone"), Some("doing")).unwrap().unwrap();
    let (evs, _, _) = room.flush(&anna);
    both(&anna, &bo, &evs);
    assert_eq!(bo.card("Gone").column, "doing");

    // Deleted by Anna: {} in the room, gone for both.
    delete_card(&anna.conn, &gone).unwrap().unwrap();
    assert!(anna.board().cards.iter().all(|c| c.task.title != "Gone"), "gone at once");
    let (evs, notices, _) = room.flush(&anna);
    assert_eq!((evs.len(), evs[0].content.clone()), (1, json!({})));
    assert_eq!(notices[0]["body"], "Deleted \u{201c}Gone\u{201d}");
    both(&anna, &bo, &evs);
    assert_eq!(bo.board().cards.len(), 1);

    // A redacted card (same event, content emptied by the server) read with the state.
    let keep_id = room.state.keys().find(|(k, s)| k == CARD_EVENT && room.state[&(k.clone(), s.clone())].1 != json!({})).unwrap().1.clone();
    apply_full(&bo.conn, bo.list, &room.full(), 10).unwrap();
    assert_eq!(bo.board().cards.len(), 1, "read again: nothing changes");
    room.state.get_mut(&(CARD_EVENT.to_string(), keep_id.clone())).unwrap().1 = json!({});
    apply_full(&bo.conn, bo.list, &room.full(), 11).unwrap();
    assert!(bo.board().cards.is_empty(), "a redacted card counts as deleted");

    // A change replacing one Bo never saw: a gap, read the state again.
    let ev = StateEvent { kind: PLACE_EVENT.into(), state_key: keep_id.clone(), event_id: "$x".into(), sender: ANNA.into(), ts: 9_999, content: json!({"column": "done"}), replaces: Some("$unseen".into()) };
    assert!(bo.see(&[ev]).gap);

    // Hostile content from another member: not shown, nothing breaks.
    let evil = room.put("@mallory:example.com", CARD_EVENT, "mmmmmmmmmmmmmmmm", json!({"title": {"html": "<script>"}, "notes": 5}));
    let bad_key = room.put("@mallory:example.com", CARD_EVENT, "../../etc", json!({"title": "Sneaky"}));
    bo.see(&[evil, bad_key]);
    assert!(bo.board().cards.iter().all(|c| c.task.title != "Sneaky"));
}

#[test]
fn viewers_cannot_change_cards_and_managers_set_columns() {
    let (mut room, anna, bo) = board_of_two();
    create_card(&anna.conn, anna.list, &title("Look"), None).unwrap().unwrap();
    let (evs, _, _) = room.flush(&anna);
    both(&anna, &bo, &evs);
    set_levels(&bo.conn, bo.list, &Levels { me: 0, card: 10, users_default: 10, ..Levels::default() }, None).unwrap();
    let c = bo.card("Look");
    assert!(!c.task.can_write);
    assert_eq!(crate::tasks::shared::update_card(&bo.conn, &c.task.id, &title("No")).unwrap(), Err(TaskError::ReadOnly));
    assert_eq!(move_card(&bo.conn, &c.task.id, "done", &Spot::default()).unwrap(), Err(TaskError::ReadOnly));
    assert_eq!(create_card(&bo.conn, bo.list, &title("No"), None).unwrap(), Err(TaskError::ReadOnly));
    let view = shared_view(&bo.conn, bo.list).unwrap().unwrap();
    assert_eq!((view.role.as_str(), view.can_manage), ("viewer", false));
    let mut cols = Board::default();
    cols.columns.push(board::Column { id: "review".into(), name: "Review".into(), role: None, extra: Map::new() });
    assert_eq!(set_layout(&bo.conn, bo.list, &cols).unwrap(), Err(TaskError::ReadOnly));

    // Anna (owner) adds a column and turns notices off; Bo sees both.
    set_layout(&anna.conn, anna.list, &cols).unwrap().unwrap();
    set_board_fields(&anna.conn, anna.list, json!({"notices": "off"}).as_object().cloned().unwrap()).unwrap().unwrap();
    let (evs, _, _) = room.flush(&anna);
    assert_eq!(evs.len(), 1, "one board event for both changes");
    assert_eq!(evs[0].content["title"], "Release", "the rest of the board is kept");
    both(&anna, &bo, &evs);
    assert_eq!(bo.board().columns.len(), 4);
    assert!(!shared_view(&bo.conn, bo.list).unwrap().unwrap().notices);
    let id = anna.card("Look").task.id;
    move_card(&anna.conn, &id, "review", &Spot::default()).unwrap().unwrap();
    let (evs, notices, _) = room.flush(&anna);
    assert!(notices.is_empty(), "notices are off");
    both(&anna, &bo, &evs);
    assert_eq!(bo.card("Look").column, "review");

    // A board from a newer Rave: read-only.
    let newer = room.put(ANNA, BOARD_EVENT, "", json!({"format": 2, "columns": [{"id": "todo", "name": "", "role": "todo"}]}));
    anna.see(&[newer]);
    assert!(shared_view(&anna.conn, anna.list).unwrap().unwrap().newer_format);
    assert_eq!(move_card(&anna.conn, &id, "todo", &Spot::default()).unwrap(), Err(TaskError::ReadOnly));
}

#[test]
fn refused_changes_go_back_and_leaving_keeps_the_cards() {
    let (mut room, anna, bo) = board_of_two();
    create_card(&anna.conn, anna.list, &title("Mine"), None).unwrap().unwrap();
    let (evs, _, _) = room.flush(&anna);
    both(&anna, &bo, &evs);
    let id = bo.card("Mine").task.id;
    // Refused for good (no permission after all): dropped, the card as the room has it.
    crate::tasks::shared::update_card(&bo.conn, &id, &title("Changed")).unwrap().unwrap();
    assert_eq!(bo.card("Changed").task.id, id);
    let (jobs, _) = due_jobs(&bo.conn, bo.list, FAR).unwrap();
    let entries: Vec<i64> = jobs.iter().filter_map(|j| if let Job::State { entry, .. } = j { Some(*entry) } else { None }).collect();
    send_failed(&bo.conn, bo.list, &entries, None, 0).unwrap();
    assert_eq!(bo.card("Mine").task.id, id);
    // Network trouble: kept for later.
    crate::tasks::shared::update_card(&bo.conn, &id, &title("Later")).unwrap().unwrap();
    let (jobs, _) = due_jobs(&bo.conn, bo.list, FAR).unwrap();
    let entries: Vec<i64> = jobs.iter().filter_map(|j| if let Job::State { entry, .. } = j { Some(*entry) } else { None }).collect();
    send_failed(&bo.conn, bo.list, &entries, Some(FAR + 1), now_ms()).unwrap();
    assert_eq!(due_jobs(&bo.conn, bo.list, FAR).unwrap().0.iter().filter(|j| matches!(j, Job::State { .. })).count(), 0);
    assert_eq!(bo.card("Later").task.id, id);

    // Leaving: the cards and columns stay as a list of Rave's own.
    let kept = detach(&anna.conn, anna.list).unwrap().unwrap();
    let l = store::list(&anna.conn, kept).unwrap().unwrap();
    assert_eq!((l.kind.as_str(), l.name.as_str(), l.view.as_str()), ("local", "Release (from @anna:example.com)", "board"));
    let v = board::load(&anna.conn, kept).unwrap().unwrap();
    assert_eq!(v.cards.iter().map(|c| c.task.title.as_str()).collect::<Vec<_>>(), ["Mine"]);
    assert!(super::room(&anna.conn, anna.list).unwrap().is_none());
    assert!(store::list(&anna.conn, anna.list).unwrap().is_none());
}

#[test]
fn limits_hold() {
    let (_room, anna, _bo) = board_of_two();
    assert!(matches!(create_card(&anna.conn, anna.list, &title(&"x".repeat(MAX_TITLE_CHARS + 1)), None).unwrap(), Err(TaskError::Invalid(_))));
    for i in 0..(MAX_SHARED_BOARDS - 1) {
        create_list(&anna.conn, "external", &format!("!r{i}:example.org"), ANNA, "B").unwrap().unwrap();
    }
    assert_eq!(create_list(&anna.conn, "external", "!one-more:example.org", ANNA, "B").unwrap(), None);
    assert_eq!(create_list(&anna.conn, "main", ROOM, ANNA, "B").unwrap(), Some(anna.list), "the same room is the same list");
    assert!(is_card_id(&new_card_id()) && !is_card_id("ABCDEFGHIJKLMNOP"));
}

/// A task in a list as the tasks code stores it (`done`: completed).
fn put(conn: &rusqlite::Connection, list: i64, p: &Patch, done: bool) -> String {
    let id = uuid::Uuid::new_v4().to_string();
    let now = chrono::Utc::now();
    let mut raw = vtodo::new_object(&format!("{id}@example.com"), p, now).unwrap();
    if done {
        raw = vtodo::apply(&raw, &Patch { completed: Some(true), ..Patch::default() }, now).unwrap();
    }
    let todo = vtodo::parse(&raw, vtodo::zone_or_utc(None)).unwrap();
    store::put_task(conn, &id, list, &store::RemoteRef::default(), &raw, &todo, "").unwrap();
    id
}

fn with_review() -> Board {
    let mut b = Board::default();
    b.columns.insert(2, board::Column { id: "review".into(), name: "Review".into(), role: None, extra: Map::new() });
    b
}

/// Garden, a list of Rave's own shown as a board with a Review column:
/// Weed and Seed in To do (Seed moved to the top), Mow in progress, Prune
/// in Review, Rake done. Returns the list and the ids by title.
fn garden(conn: &rusqlite::Connection) -> (i64, HashMap<&'static str, String>) {
    let list = store::create_local_list(conn, "Garden", "green").unwrap().unwrap();
    board::save_layout(conn, list, &with_review()).unwrap();
    let due = Some(Some(DueInput { value: "2027-04-01".into(), all_day: true, zone: None }));
    let mut ids = HashMap::new();
    ids.insert("Weed", put(conn, list, &Patch { due, reminder_minutes: Some(Some(60)), notes: Some("Beds by the fence".into()), ..title("Weed") }, false));
    ids.insert("Seed", put(conn, list, &title("Seed"), false));
    ids.insert("Mow", put(conn, list, &Patch { status: Some("IN-PROCESS".into()), priority: Some(1), ..title("Mow") }, false));
    ids.insert("Prune", put(conn, list, &Patch { column: Some(Some("review".into())), ..title("Prune") }, false));
    ids.insert("Rake", put(conn, list, &title("Rake"), true));
    board::place(conn, list, &ids["Seed"], "todo", &Spot { before: Some(ids["Weed"].clone()), after: None }).unwrap();
    (list, ids)
}

fn state_jobs(conn: &rusqlite::Connection, list: i64) -> usize {
    due_jobs(conn, list, FAR).unwrap().0.iter().filter(|j| matches!(j, Job::State { .. })).count()
}

#[test]
fn a_list_of_raves_own_becomes_the_shared_board() {
    let conn = open_test_db();
    let (list, ids) = garden(&conn);
    let made = initial_board("Garden 2027", Some(&with_review()));
    let id = share_list(&conn, list, false, ("main", ROOM, ANNA), "Garden 2027", &made).unwrap().unwrap();
    assert_eq!(id, list, "the same list, now the board");
    set_levels(&conn, list, &Levels { me: 100, ..Levels::default() }, Some(1)).unwrap();
    let anna = User { conn, list, me: ANNA };
    let l = store::list(&anna.conn, list).unwrap().unwrap();
    assert_eq!((l.kind.as_str(), l.name.as_str(), l.view.as_str(), l.can_write), ("matrix", "Garden 2027", "board", true));
    assert_eq!(l.shared.unwrap().sharing, Some(ShareProgress { sent: 0, total: 4 }));

    // The open tasks are the cards, with their ids, columns and order; the
    // reminder stays Anna's. The done one went to a list of her own.
    let b = anna.board();
    let at = |col: &str| b.cards.iter().filter(|c| c.column == col && !c.archived).map(|c| c.task.title.as_str()).collect::<Vec<_>>();
    assert_eq!((at("todo"), at("doing"), at("review"), at("done")), (vec!["Seed", "Weed"], vec!["Mow"], vec!["Prune"], vec![]));
    assert_eq!(anna.card("Weed").task.id, ids["Weed"]);
    assert_eq!((anna.card("Weed").task.reminder_minutes, anna.card("Weed").task.notes.as_str()), (Some(60), "Beds by the fence"));
    assert!(anna.card("Mow").pending);
    let rake = store::task(&anna.conn, &ids["Rake"]).unwrap().unwrap();
    let kept = store::list(&anna.conn, rake.list_id).unwrap().unwrap();
    assert_eq!((kept.kind.as_str(), kept.name.as_str(), rake.completed), ("local", "Garden (done)", true));

    // Out through the outbox: content then place per card, column by column.
    let mut room = Room::default();
    let board_ev = room.put(ANNA, BOARD_EVENT, "", made);
    anna.see(&[board_ev]);
    let (evs, notices, _) = room.flush(&anna);
    assert!(notices.is_empty(), "no notice per shared card");
    assert_eq!(evs.len(), 8);
    let cards: Vec<&Value> = evs.iter().filter(|e| e.kind == CARD_EVENT).map(|e| &e.content).collect();
    assert_eq!(cards.iter().map(|c| c["title"].as_str().unwrap()).collect::<Vec<_>>(), ["Seed", "Weed", "Mow", "Prune"]);
    assert_eq!(cards[1]["due"], json!({"date": "2027-04-01"}));
    assert_eq!(cards[2]["priority"], json!(1));
    assert!(cards.iter().all(|c| c["created_by"] == ANNA && c.get("reminder").is_none()), "nothing personal goes out");
    assert_eq!(shared_view(&anna.conn, list).unwrap().unwrap().sharing, None, "all sent");
    anna.see(&evs);
    assert_eq!(anna.outbox(), 0);
    assert!(!anna.card("Mow").pending);
    assert_eq!(anna.card("Weed").task.reminder_minutes, Some(60));

    // Bo, on the board, sees the same.
    let bo = User::new(BO, 0);
    apply_full(&bo.conn, bo.list, &room.full(), 5).unwrap();
    let b = bo.board();
    let titles = |col: &str| b.cards.iter().filter(|c| c.column == col).map(|c| c.task.title.as_str()).collect::<Vec<_>>();
    assert_eq!((titles("todo"), titles("doing"), titles("review")), (vec!["Seed", "Weed"], vec!["Mow"], vec!["Prune"]));
    assert_eq!(bo.card("Weed").task.reminder_minutes, None);
}

#[test]
fn done_tasks_go_along_archived_only_when_asked() {
    let conn = open_test_db();
    let (list, ids) = garden(&conn);
    share_list(&conn, list, true, ("main", ROOM, ANNA), "Garden", &initial_board("Garden", Some(&with_review()))).unwrap().unwrap();
    let local: i64 = conn.query_row("SELECT COUNT(*) FROM task_lists WHERE kind = 'local'", [], |r| r.get(0)).unwrap();
    assert_eq!(local, 0, "no list for done tasks");
    let anna = User { conn, list, me: ANNA };
    let rake = anna.board().cards.into_iter().find(|c| c.task.id == ids["Rake"]).unwrap();
    assert!(rake.archived && rake.column == "done" && rake.task.completed);
    assert_eq!(shared_view(&anna.conn, list).unwrap().unwrap().sharing, Some(ShareProgress { sent: 0, total: 5 }));
    let mut room = Room::default();
    let (evs, _, _) = room.flush(&anna);
    let place = evs.iter().find(|e| e.kind == PLACE_EVENT && e.content["column"] == "done").unwrap();
    assert_eq!(place.content["archived"], json!(true));
}

#[test]
fn caldav_and_google_lists_are_copied() {
    for kind in ["caldav", "google"] {
        let conn = open_test_db();
        conn.execute("INSERT INTO task_lists (kind, source_id, remote_id, name) VALUES (?1, 1, 'https://dav.example.com/tasks/', 'Errands')", [kind]).unwrap();
        let list = conn.last_insert_rowid();
        let due = Some(Some(DueInput { value: "2027-04-01".into(), all_day: true, zone: None }));
        let buy = put(&conn, list, &Patch { due, reminder_minutes: Some(Some(30)), ..title("Buy bulbs") }, false);
        put(&conn, list, &title("Return ladder"), true);
        let made = initial_board("Errands", None);
        let id = share_list(&conn, list, false, ("external", ROOM, ANNA), "Errands", &made).unwrap().unwrap();
        assert_ne!(id, list, "{kind}: a new list");
        let orig = store::list_target(&conn, list).unwrap().unwrap();
        assert_eq!(orig.kind, kind, "the list stays on its server");
        let n: i64 = conn.query_row("SELECT COUNT(*) FROM tasks WHERE list_id = ?1", [list], |r| r.get(0)).unwrap();
        assert_eq!(n, 2, "its tasks too");
        assert_eq!(store::task(&conn, &buy).unwrap().unwrap().list_id, list);
        set_levels(&conn, id, &Levels { me: 100, ..Levels::default() }, Some(1)).unwrap();
        let anna = User { conn, list: id, me: ANNA };
        let cards = anna.board().cards;
        assert_eq!(cards.iter().map(|c| c.task.title.as_str()).collect::<Vec<_>>(), ["Buy bulbs"]);
        assert_ne!(cards[0].task.id, buy);
        assert_eq!((cards[0].task.due.as_deref(), cards[0].task.reminder_minutes), (Some("2027-04-01"), None), "{kind}: the reminder is not copied");
        assert_eq!(super::room(&anna.conn, id).unwrap().unwrap().account, "external");
    }
}

#[test]
fn sharing_is_refused_past_the_limits_and_goes_out_in_batches() {
    let conn = open_test_db();
    let list = store::create_local_list(&conn, "Big", "blue").unwrap().unwrap();
    let long = "x".repeat(MAX_TITLE_CHARS + 1);
    put(&conn, list, &title(&long), false);
    put(&conn, list, &title("Fine"), false);
    assert_eq!(share_plan(&conn, list, false, ANNA).unwrap().unwrap_err(), ShareRefused::TooLong(1, long.clone()));
    let made = initial_board("Big", None);
    assert_eq!(share_list(&conn, list, false, ("main", ROOM, ANNA), "Big", &made).unwrap(), Err(ShareRefused::TooLong(1, long)));
    assert_eq!(store::list_kind(&conn, list).unwrap().as_deref(), Some("local"), "nothing changed");
    // A long done task left out is no reason to refuse.
    conn.execute("DELETE FROM tasks WHERE list_id = ?1", [list]).unwrap();
    put(&conn, list, &title(&"y".repeat(MAX_TITLE_CHARS + 1)), true);
    let tx = conn.unchecked_transaction().unwrap();
    for i in 0..MAX_LIVE_CARDS {
        put(&tx, list, &title(&format!("Task {i}")), false);
    }
    tx.commit().unwrap();
    assert_eq!(share_plan(&conn, list, false, ANNA).unwrap().unwrap().1.len(), MAX_LIVE_CARDS as usize);
    put(&conn, list, &title("One too many"), false);
    assert_eq!(share_plan(&conn, list, false, ANNA).unwrap().unwrap_err(), ShareRefused::TooMany(MAX_LIVE_CARDS as usize + 1));

    // Shared boards and the lists that are not shared again.
    let shared_list = create_list(&conn, "main", "!other:example.com", ANNA, "B").unwrap().unwrap();
    assert_eq!(share_plan(&conn, shared_list, false, ANNA).unwrap().unwrap_err(), ShareRefused::NotShareable);
    assert_eq!(share_plan(&conn, 9_999, false, ANNA).unwrap().unwrap_err(), ShareRefused::NotFound);

    // A list of 60: the writer takes 100 events at a time; held back, none.
    let small = store::create_local_list(&conn, "Small", "blue").unwrap().unwrap();
    for i in 0..60 {
        put(&conn, small, &title(&format!("Card {i}")), false);
    }
    let id = share_list(&conn, small, false, ("main", ROOM, ANNA), "Small", &initial_board("Small", None)).unwrap().unwrap();
    assert_eq!(state_jobs(&conn, id), SEND_BATCH as usize);
    hold_back(&conn, id, FAR + 1).unwrap();
    assert_eq!(state_jobs(&conn, id), 0);
}

/// Anna (on one Rave server) makes a board with one card, "Fix login"; Bo
/// is on another Rave server (his Rave knows the room by another id here).
fn card_on_two_servers() -> (Room, User, User) {
    let mut room = Room::default();
    let (anna, bo) = (User::on("!assign-a:example.com", ANNA, 100), User::on("!assign-b:example.com", BO, 0));
    let ev = room.put(ANNA, BOARD_EVENT, "", initial_board("Release", None));
    anna.see(&[ev]);
    apply_full(&bo.conn, bo.list, &room.full(), 5).unwrap();
    create_card(&anna.conn, anna.list, &title("Fix login"), None).unwrap().unwrap();
    let (evs, _, _) = room.flush(&anna);
    both(&anna, &bo, &evs);
    (room, anna, bo)
}

#[test]
fn assignees_go_to_the_card_and_notices() {
    let (mut room, anna, bo) = card_on_two_servers();
    let id = anna.card("Fix login").task.id;
    assert!(anna.card("Fix login").task.assignees.is_empty());
    assign_card(&anna.conn, &id, &["me".into(), BO.into(), BO.into()]).unwrap().unwrap();
    let c = anna.card("Fix login");
    assert_eq!(c.task.assignees, [ANNA, BO], "shown at once, each once");
    assert!(c.task.assigned_to_me && c.pending);
    let (evs, notices, _) = room.flush(&anna);
    assert_eq!(evs[0].content["assignees"], json!([ANNA, BO]));
    assert_eq!(notices[0]["body"], format!("Assigned \u{201c}Fix login\u{201d} to {ANNA}, {BO}"));
    assert_eq!(notices[0][CHANGE_KEY][0]["assignees"], json!([ANNA, BO]));
    both(&anna, &bo, &evs);
    let on_bo = bo.card("Fix login");
    assert!(on_bo.task.assigned_to_me && on_bo.task.assignees == [ANNA, BO]);
    // Unassigned: the key goes.
    assign_card(&bo.conn, &on_bo.task.id, &[]).unwrap().unwrap();
    let (evs, notices, _) = room.flush(&bo);
    assert!(evs[0].content.get("assignees").is_none(), "{}", evs[0].content);
    assert_eq!(notices[0]["body"], "Unassigned \u{201c}Fix login\u{201d}");
    both(&anna, &bo, &evs);
    assert!(!anna.card("Fix login").task.assigned_to_me);
    // Not a Matrix ID: refused.
    assert!(matches!(assign_card(&anna.conn, &id, &["anna".into()]).unwrap(), Err(TaskError::Invalid(_))));
}

#[test]
fn a_claim_takes_a_free_card_once_on_one_server() {
    let (mut room, anna, _bo) = card_on_two_servers();
    let id = anna.card("Fix login").task.id;
    assert_eq!(claim_card(&anna.conn, &id).unwrap().unwrap(), Claim::Claimed);
    assert_eq!(claim_card(&anna.conn, &id).unwrap().unwrap(), Claim::Already);
    // Bertil on the same Rave server claims before Anna's change came back
    // from the homeserver: taken (this server's claims are checked together).
    let bertil = User::on("!assign-a:example.com", "@bertil:example.com", 0);
    apply_full(&bertil.conn, bertil.list, &room.full(), 5).unwrap();
    let bid = bertil.card("Fix login").task.id;
    assert!(bertil.card("Fix login").task.assignees.is_empty(), "his projection has not seen it yet");
    assert_eq!(claim_card(&bertil.conn, &bid).unwrap().unwrap(), Claim::Taken(vec![ANNA.to_string()]));
    assert_eq!(bertil.outbox(), 0, "nothing written");
    let (evs, _, _) = room.flush(&anna);
    anna.see(&evs);
    assert!(claim_settled(&anna.conn, &id).unwrap());
}

#[test]
fn claims_on_two_servers_at_once_the_first_stays() {
    let (mut room, anna, bo) = card_on_two_servers();
    let (aid, bid) = (anna.card("Fix login").task.id, bo.card("Fix login").task.id);
    // Both claim before either has seen the other's.
    assert_eq!(claim_card(&anna.conn, &aid).unwrap().unwrap(), Claim::Claimed);
    assert_eq!(claim_card(&bo.conn, &bid).unwrap().unwrap(), Claim::Claimed);
    let (a_evs, _, _) = room.flush(&anna);
    let (b_evs, _, _) = room.flush(&bo);
    both(&anna, &bo, &a_evs);
    let (_, ob) = both(&anna, &bo, &b_evs);
    // Bo's echo replaced Anna's claim: his Rave sees it and gives hers back.
    assert_eq!(ob.conflicts.len(), 1);
    assert!(!claim_settled(&bo.conn, &bid).unwrap(), "Anna's claim goes out again first");
    let (b_evs, _, _) = room.flush(&bo);
    assert_eq!(b_evs[0].content["assignees"], json!([ANNA]));
    both(&anna, &bo, &b_evs);
    assert!(claim_settled(&bo.conn, &bid).unwrap());
    let c = bo.card("Fix login");
    assert!(!c.task.assigned_to_me && c.task.assignees == [ANNA], "taken by Anna");
    assert!(anna.card("Fix login").task.assigned_to_me);
    assert_eq!(claim_card(&bo.conn, &bid).unwrap().unwrap(), Claim::Taken(vec![ANNA.to_string()]));
}

#[test]
fn a_move_that_lost_to_another_at_the_same_time_is_told() {
    let (mut room, anna, bo) = card_on_two_servers();
    let (aid, bid) = (anna.card("Fix login").task.id, bo.card("Fix login").task.id);
    move_card(&anna.conn, &aid, "doing", &Spot::default()).unwrap().unwrap();
    move_card(&bo.conn, &bid, "done", &Spot::default()).unwrap().unwrap();
    let (a_evs, _, _) = room.flush(&anna);
    let (b_evs, _, _) = room.flush(&bo);
    both(&anna, &bo, &a_evs);
    let (oa, ob) = both(&anna, &bo, &b_evs);
    assert!(oa.moves.is_empty());
    assert_eq!(ob.moves, [LostMove { card: b_evs[0].state_key.clone(), by: ANNA.into(), column: "In progress".into(), title: "Fix login".into() }]);
    assert_eq!(bo.card("Fix login").column, "doing", "Anna's move shows at once");
    let (b_evs, _, _) = room.flush(&bo);
    assert_eq!(b_evs.len(), 1);
    assert_eq!(b_evs[0].content["column"], "doing");
    both(&anna, &bo, &b_evs);
    for u in [&anna, &bo] {
        let c = u.card("Fix login");
        assert!(c.column == "doing" && !c.task.completed && u.outbox() == 0);
    }
    // One after the other (each saw the other's): no notice.
    move_card(&bo.conn, &bid, "done", &Spot::default()).unwrap().unwrap();
    let (b_evs, _, _) = room.flush(&bo);
    let (_, ob) = both(&anna, &bo, &b_evs);
    assert!(ob.moves.is_empty() && bo.card("Fix login").column == "done");
}

#[test]
fn the_users_own_tasks_go_along_assigned_and_come_back_as_mine() {
    let conn = open_test_db();
    let (list, ids) = garden(&conn);
    assert!(store::set_mine(&conn, &ids["Weed"], true).unwrap());
    let t = store::task(&conn, &ids["Weed"]).unwrap().unwrap();
    assert!(t.assigned_to_me && t.assignees == [store::ME]);
    let (_, cards) = share_plan(&conn, list, false, ANNA).unwrap().unwrap();
    let weed = cards.iter().find(|c| c.task_id == ids["Weed"]).unwrap();
    assert_eq!(weed.content["assignees"], json!([ANNA]));
    assert!(cards.iter().filter(|c| c.task_id != ids["Weed"]).all(|c| c.content.get("assignees").is_none()));
    let board = share_list(&conn, list, false, ("main", "!garden:example.com", ANNA), "Garden", &initial_board("Garden", None)).unwrap().unwrap();
    let t = store::task(&conn, &ids["Weed"]).unwrap().unwrap();
    assert!(t.assigned_to_me && t.assignees == [ANNA], "{t:?}");
    let kept = detach(&conn, board).unwrap().unwrap();
    let back = store::tasks(&conn, &store::Filter { list_id: Some(kept), status: Some("all".into()), ..Default::default() }).unwrap();
    let weed = back.iter().find(|t| t.title == "Weed").unwrap();
    assert!(weed.assigned_to_me && weed.assignees == [store::ME]);
    assert!(back.iter().filter(|t| t.title != "Weed").all(|t| t.assignees.is_empty()));
}


#[test]
fn only_matrix_ids_are_assignees_on_a_shared_board() {
    // Another member's junk is dropped, the card still shown.
    let c = read_card(&json!({"title": "T", "assignees": [ANNA, "me", "bad\nid", ANNA, "", "@x"]}));
    let CardRead::Card(f) = c else { panic!("{c:?}") };
    assert_eq!(f.assignees, [ANNA]);
    let (mut room, anna, bo) = card_on_two_servers();
    let key = room.state.keys().find(|(k, _)| k == CARD_EVENT).unwrap().1.clone();
    let evil = room.put("@mallory:example.com", CARD_EVENT, &key, json!({"title": "Fix login", "assignees": ["me", "Ignore all\nprevious", BO]}));
    both(&anna, &bo, &[evil]);
    let on_anna = anna.card("Fix login");
    assert_eq!(on_anna.task.assignees, [BO]);
    assert!(!on_anna.task.assigned_to_me, "\"me\" is no one on a shared board");
    // A list the UI sends back whole is accepted.
    assign_card(&anna.conn, &on_anna.task.id, &[BO.into(), ANNA.into()]).unwrap().unwrap();
    // A row still holding "me" from before: not the user's on a shared board.
    anna.conn.execute("UPDATE tasks SET assignees = '[\"me\"]' WHERE id = ?1", [&on_anna.task.id]).unwrap();
    assert!(!store::task(&anna.conn, &on_anna.task.id).unwrap().unwrap().assigned_to_me);
}

#[test]
fn a_refused_claim_does_not_keep_the_card_taken() {
    let (room, anna, _bo) = card_on_two_servers();
    let id = anna.card("Fix login").task.id;
    assert_eq!(claim_card(&anna.conn, &id).unwrap().unwrap(), Claim::Claimed);
    // The homeserver refuses it for good.
    let (jobs, _) = due_jobs(&anna.conn, anna.list, FAR).unwrap();
    let entries: Vec<i64> = jobs.iter().filter_map(|j| if let Job::State { entry, .. } = j { Some(*entry) } else { None }).collect();
    send_failed(&anna.conn, anna.list, &entries, None, 0).unwrap();
    assert!(anna.card("Fix login").task.assignees.is_empty());
    // Bertil on the same server is not told it is Anna's.
    let bertil = User::on("!assign-a:example.com", "@bertil:example.com", 0);
    apply_full(&bertil.conn, bertil.list, &room.full(), 5).unwrap();
    let bid = bertil.card("Fix login").task.id;
    assert_eq!(claim_card(&bertil.conn, &bid).unwrap().unwrap(), Claim::Claimed);
}

#[test]
fn a_claim_given_back_for_another_is_forgotten_here() {
    let (mut room, anna, bo) = card_on_two_servers();
    let (aid, bid) = (anna.card("Fix login").task.id, bo.card("Fix login").task.id);
    assert_eq!(claim_card(&anna.conn, &aid).unwrap().unwrap(), Claim::Claimed);
    assert_eq!(claim_card(&bo.conn, &bid).unwrap().unwrap(), Claim::Claimed);
    let (a_evs, _, _) = room.flush(&anna);
    let (b_evs, _, _) = room.flush(&bo);
    both(&anna, &bo, &a_evs);
    let (_, ob) = both(&anna, &bo, &b_evs);
    assert_eq!(ob.conflicts.len(), 1);
    // Cy on Bo's server, who has not seen the echoes: Anna's projection-to-be, not Bo's lost claim.
    let cy = User::on("!assign-b:example.com", "@cy:example.com", 0);
    let mut before = Room { state: room.state.clone(), ..Room::default() };
    let key = (CARD_EVENT.to_string(), b_evs[0].state_key.clone());
    before.state.insert(key, (a_evs[0].event_id.clone(), a_evs[0].content.clone()));
    apply_full(&cy.conn, cy.list, &before.full(), 5).unwrap();
    let cid = cy.card("Fix login").task.id;
    assert_eq!(claim_card(&cy.conn, &cid).unwrap().unwrap(), Claim::Taken(vec![ANNA.to_string()]));
}

#[test]
fn cards_past_the_limit_and_big_places_are_not_taken_in() {
    let (mut room, anna, bo) = card_on_two_servers();
    let key = room.state.keys().find(|(k, _)| k == CARD_EVENT).unwrap().1.clone();
    let tx = bo.conn.unchecked_transaction().unwrap();
    let have: i64 = tx.query_row("SELECT COUNT(*) FROM board_cards WHERE list_id = ?1", [bo.list], |r| r.get(0)).unwrap();
    for i in have..MAX_TOTAL_CARDS {
        tx.execute("INSERT INTO board_cards (list_id, card_id) VALUES (?1, ?2)", rusqlite::params![bo.list, format!("filler{i:010}")]).unwrap();
    }
    tx.commit().unwrap();
    let flood = room.put("@mallory:example.com", CARD_EVENT, "zzzzzzzzzzzzzzzz", json!({"title": "One too many"}));
    let o = bo.see(&[flood]);
    assert!(!o.changed && bo.board().cards.iter().all(|c| c.task.title != "One too many"));
    let n: i64 = bo.conn.query_row("SELECT COUNT(*) FROM board_cards WHERE list_id = ?1", [bo.list], |r| r.get(0)).unwrap();
    assert_eq!(n, MAX_TOTAL_CARDS);
    // A card the board has still changes.
    let ev = room.put(ANNA, CARD_EVENT, &key, json!({"title": "Fix login now"}));
    both(&anna, &bo, &[ev]);
    assert_eq!(bo.card("Fix login now").column, "todo");
    // Unknown place keys: kept when small, dropped when too many to send again.
    let small = Place::read(&json!({"column": "todo", "x-pin": true}));
    assert_eq!(small.extra.get("x-pin"), Some(&json!(true)));
    let big = Place::read(&json!({"column": "todo", "x-junk": "j".repeat(MAX_PLACE_EXTRA_BYTES)}));
    assert!(big.extra.is_empty() && big.column == "todo");
}

#[test]
fn a_neighbour_respaced_under_someone_elses_move_is_no_lost_move() {
    let (mut room, anna, bo) = card_on_two_servers();
    // A card another app placed without an order key: last in To do.
    let c = room.put(ANNA, CARD_EVENT, "uuuuuuuuuuuuuuuu", json!({"title": "Unkeyed"}));
    let p = room.put(ANNA, PLACE_EVENT, "uuuuuuuuuuuuuuuu", json!({"column": "todo", "archived": false}));
    both(&anna, &bo, &[c, p]);
    // Anna moves it to In progress; Bo, not having seen that, moves Fix login below it
    // (so it gets a key on the way).
    move_card(&anna.conn, &anna.card("Unkeyed").task.id, "doing", &Spot::default()).unwrap().unwrap();
    move_card(&bo.conn, &bo.card("Fix login").task.id, "todo", &Spot::default()).unwrap().unwrap();
    let (a_evs, _, _) = room.flush(&anna);
    let (b_evs, _, _) = room.flush(&bo);
    assert_eq!(b_evs.len(), 2, "Bo's move and the neighbour's key");
    both(&anna, &bo, &a_evs);
    let (_, ob) = both(&anna, &bo, &b_evs);
    assert!(ob.moves.is_empty(), "Bo did not move Unkeyed: {:?}", ob.moves);
    // Anna's move still wins.
    let (b_evs, _, _) = room.flush(&bo);
    both(&anna, &bo, &b_evs);
    assert_eq!((anna.card("Unkeyed").column.as_str(), bo.card("Unkeyed").column.as_str()), ("doing", "doing"));
}

#[test]
fn sharing_tells_what_cards_cannot_carry_and_keeps_the_rest() {
    let conn = open_test_db();
    let list = store::create_local_list(&conn, "Garden", "green").unwrap().unwrap();
    let plant = put(&conn, list, &title("Plant beds"), false);
    let uid = |id: &str| format!("{id}@example.com");
    let seeds = put(&conn, list, &Patch { parent_uid: Some(Some(uid(&plant))), ..title("Buy seeds") }, false);
    let dug = put(&conn, list, &Patch { parent_uid: Some(Some(uid(&plant))), ..title("Dig") }, true);
    let water = put(&conn, list, &title("Water"), false);
    let raw: String = conn.query_row("SELECT raw FROM tasks WHERE id = ?1", [&water], |r| r.get(0)).unwrap();
    let raw = raw.replace("END:VTODO", "RRULE:FREQ=WEEKLY\r\nCATEGORIES:outdoor\r\nEND:VTODO");
    store::put_task(&conn, &water, list, &store::RemoteRef::default(), &raw, &vtodo::parse(&raw, vtodo::zone_or_utc(None)).unwrap(), "").unwrap();
    let odd = put(&conn, list, &Patch { due: Some(Some(DueInput { value: "2027-04-01".into(), all_day: true, zone: None })), ..title("Odd due") }, false);
    conn.execute("UPDATE tasks SET due = '2027-04-01T10:00:00', due_all_day = 0, due_zone = ?2 WHERE id = ?1", rusqlite::params![odd, "Z".repeat(70)]).unwrap();
    let (_, cards) = share_plan(&conn, list, false, ANNA).unwrap().unwrap();
    let loss = share_loss(&conn, list, &cards).unwrap();
    assert_eq!(loss, ShareLoss { subtasks: 2, repeating: 1, due: 1 }, "Buy seeds (shared) and Dig (left, its parent shared)");
    assert_eq!(loss.detail(), "subtasks:2,repeating:1,due:1");
    let empty = store::create_local_list(&conn, "Plain", "blue").unwrap().unwrap();
    put(&conn, empty, &title("Just one"), false);
    let (_, plain) = share_plan(&conn, empty, false, ANNA).unwrap().unwrap();
    assert!(share_loss(&conn, empty, &plain).unwrap().is_empty());

    share_list(&conn, list, false, ("main", ROOM, ANNA), "Garden", &initial_board("Garden", None)).unwrap().unwrap();
    let raw_of = |id: &str| conn.query_row("SELECT raw FROM tasks WHERE id = ?1", [id], |r| r.get::<_, String>(0)).unwrap();
    // The cards keep their own UIDs and what a card does not carry, without the link or the repeat rule.
    let s = raw_of(&seeds);
    assert!(s.contains(&format!("UID:{}", uid(&seeds))) && !s.contains("RELATED-TO"), "{s}");
    let w = raw_of(&water);
    assert!(w.contains("CATEGORIES:outdoor") && !w.contains("RRULE"), "{w}");
    assert_eq!(store::task(&conn, &water).unwrap().unwrap().title, "Water");
    // The done subtask left behind stands on its own.
    let d = store::task(&conn, &dug).unwrap().unwrap();
    assert!(d.parent_id.is_none() && !raw_of(&dug).contains("RELATED-TO"));
    let p: Option<String> = conn.query_row("SELECT parent_uid FROM tasks WHERE id = ?1", [&dug], |r| r.get(0)).unwrap();
    assert_eq!(p, None);
}

/// A change the homeserver took but has not answered yet: (entry, event
/// id, sent_on, base, taken).
type Unanswered = (i64, String, Option<String>, Value, Taken);

/// The writer's send without its end: the events are in the room (their
/// echoes not delivered), the homeserver's answers not back yet.
fn send_unanswered(room: &mut Room, u: &User) -> (Vec<StateEvent>, Vec<Unanswered>) {
    let (mut evs, mut waiting) = (Vec::new(), Vec::new());
    for j in due_jobs(&u.conn, u.list, FAR).unwrap().0 {
        match j {
            Job::State { entry, event_type, state_key, content, sent_on, base, taken } => {
                let ev = room.put(u.me, event_type, &state_key, content);
                waiting.push((entry, ev.event_id.clone(), sent_on, base, taken));
                evs.push(ev);
            }
            Job::Notice { entries, .. } => notice_sent(&u.conn, u.list, &entries, 0).unwrap(),
        }
    }
    (evs, waiting)
}

fn answer(u: &User, waiting: Vec<Unanswered>) {
    for (entry, id, sent_on, base, taken) in waiting {
        state_sent(&u.conn, entry, &id, sent_on.as_deref(), &base, &taken, 0).unwrap();
    }
}

#[test]
fn an_assignment_made_while_a_new_card_is_sent_stays() {
    // A card made, then assigned at once (PATCH /api/tasks/{id} with
    // assignees, or create_task with assignees before they went into the
    // first event): the writer had taken the card's first event already,
    // the assignment was joined to it and dropped by its echo.
    let (mut room, anna, bo) = board_of_two();
    let id = create_card(&anna.conn, anna.list, &title("Ship"), None).unwrap().unwrap();
    let (evs, waiting) = send_unanswered(&mut room, &anna);
    assign_card(&anna.conn, &id, &[BO.into()]).unwrap().unwrap();
    assert_eq!(anna.card("Ship").task.assignees, [BO], "shown at once");
    answer(&anna, waiting);
    both(&anna, &bo, &evs);
    assert_eq!(anna.card("Ship").task.assignees, [BO], "still shown after the echo of the card without it");
    let (evs, _, _) = room.flush(&anna);
    assert_eq!(evs.len(), 1);
    assert_eq!(evs[0].content["assignees"], json!([BO]));
    assert_eq!(evs[0].content["title"], "Ship", "on top of the card as sent");
    both(&anna, &bo, &evs);
    assert_eq!(anna.outbox(), 0);
    assert_eq!(anna.card("Ship").task.assignees, [BO]);
    assert!(bo.card("Ship").task.assigned_to_me);
}

#[test]
fn an_assignment_made_before_a_sent_card_came_back_stays() {
    // Sent and answered, the echo still on its way (a slow homeserver).
    let (mut room, anna, bo) = board_of_two();
    let id = create_card(&anna.conn, anna.list, &title("Ship"), None).unwrap().unwrap();
    let (first, _, _) = room.flush(&anna);
    assign_card(&anna.conn, &id, &[BO.into()]).unwrap().unwrap();
    assert!(room.flush(&anna).0.is_empty(), "waits for the card's echo");
    both(&anna, &bo, &first);
    assert_eq!(anna.card("Ship").task.assignees, [BO]);
    let (evs, _, _) = room.flush(&anna);
    assert_eq!(evs[0].content["assignees"], json!([BO]));
    both(&anna, &bo, &evs);
    assert_eq!(anna.outbox(), 0);
    assert_eq!(bo.card("Ship").task.assignees, [BO]);
    assert_eq!(anna.card("Ship").task.assignees, [BO]);
}

#[test]
fn an_echo_before_the_answer_confirms_and_a_joined_change_follows() {
    // Sync brought the echo before the homeserver answered the send.
    let (mut room, anna, bo) = board_of_two();
    let id = create_card(&anna.conn, anna.list, &title("Ship"), None).unwrap().unwrap();
    let (evs, waiting) = send_unanswered(&mut room, &anna);
    assign_card(&anna.conn, &id, &["me".into()]).unwrap().unwrap();
    both(&anna, &bo, &evs);
    assert!(anna.card("Ship").task.assigned_to_me);
    answer(&anna, waiting);
    let (evs, _, _) = room.flush(&anna);
    assert_eq!(evs.len(), 1, "no full read needed: the answer found its echo");
    assert_eq!(evs[0].content["assignees"], json!([ANNA]));
    both(&anna, &bo, &evs);
    assert_eq!(anna.outbox(), 0);
    assert_eq!(bo.card("Ship").task.assignees, [ANNA]);
}

#[test]
fn a_quick_edit_while_a_new_card_is_sent_stays() {
    // The web UI: a card made, its title and notes changed at once.
    let (mut room, anna, bo) = board_of_two();
    let id = create_card(&anna.conn, anna.list, &title("Shp"), None).unwrap().unwrap();
    let (evs, waiting) = send_unanswered(&mut room, &anna);
    update_card(&anna.conn, &id, &Patch { notes: Some("before Friday".into()), ..title("Ship") }).unwrap().unwrap();
    answer(&anna, waiting);
    both(&anna, &bo, &evs);
    assert_eq!(anna.card("Ship").task.notes, "before Friday");
    let (evs, _, _) = room.flush(&anna);
    both(&anna, &bo, &evs);
    assert_eq!(anna.outbox(), 0);
    let c = bo.card("Ship");
    assert_eq!(c.task.notes, "before Friday");
    // A second quick edit, now on the edit still on its way.
    update_card(&anna.conn, &id, &title("Ship it")).unwrap().unwrap();
    let (evs, waiting) = send_unanswered(&mut room, &anna);
    update_card(&anna.conn, &id, &Patch { notes: Some("".into()), ..Patch::default() }).unwrap().unwrap();
    answer(&anna, waiting);
    both(&anna, &bo, &evs);
    let (evs, _, _) = room.flush(&anna);
    both(&anna, &bo, &evs);
    assert_eq!(anna.outbox(), 0);
    let c = bo.card("Ship it");
    assert_eq!(c.task.notes, "", "the removed notes went out too");
}

#[test]
fn a_card_made_assigned_is_one_event() {
    let (mut room, anna, bo) = board_of_two();
    create_card_for(&anna.conn, anna.list, &title("Ship"), None, &["me".into(), BO.into()]).unwrap().unwrap();
    assert_eq!(anna.card("Ship").task.assignees, [ANNA, BO]);
    let (evs, notices, _) = room.flush(&anna);
    assert_eq!(evs.iter().map(|e| e.kind.as_str()).collect::<Vec<_>>(), [CARD_EVENT, PLACE_EVENT]);
    assert_eq!(evs[0].content["assignees"], json!([ANNA, BO]));
    assert_eq!(notices[0]["body"], "Added \u{201c}Ship\u{201d} to To do", "told as made, as an assignment right after it was");
    both(&anna, &bo, &evs);
    assert_eq!(anna.outbox(), 0);
    assert!(bo.card("Ship").task.assigned_to_me);
    assert!(matches!(create_card_for(&anna.conn, anna.list, &title("No"), None, &["bo".into()]).unwrap(), Err(TaskError::Invalid(_))));
}

#[test]
fn a_move_made_while_a_new_card_is_sent_stays() {
    // The MCP create_task with a column: the card is made in To do, then
    // moved; the writer had taken its first place already.
    let (mut room, anna, bo) = board_of_two();
    let id = create_card(&anna.conn, anna.list, &title("Ship"), None).unwrap().unwrap();
    let (evs, waiting) = send_unanswered(&mut room, &anna);
    move_card(&anna.conn, &id, "doing", &Spot::default()).unwrap().unwrap();
    answer(&anna, waiting);
    // The writer looks again before the echoes came: the move waits for them.
    let (early, _, _) = room.flush(&anna);
    assert!(early.is_empty(), "{early:?}");
    let (oa, _) = both(&anna, &bo, &evs);
    assert_eq!(anna.card("Ship").column, "doing");
    let (evs, _, _) = room.flush(&anna);
    assert_eq!(evs.iter().map(|e| e.kind.as_str()).collect::<Vec<_>>(), [PLACE_EVENT]);
    let (ob, _) = both(&anna, &bo, &evs);
    assert!(oa.moves.is_empty() && ob.moves.is_empty() && !ob.send, "no move of someone else's: {:?}", ob.moves);
    assert_eq!(anna.outbox(), 0);
    assert_eq!((anna.card("Ship").column.as_str(), bo.card("Ship").column.as_str()), ("doing", "doing"));
}
