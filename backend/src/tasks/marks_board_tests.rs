//! Labels, milestones and numbers on shared boards, without a homeserver:
//! two users' projections fed by a stand-in for the room (as
//! `shared_tests.rs` does).

use std::collections::HashMap;

use super::*;
use crate::db::pool::open_test_db;
use crate::tasks::shared::{self, apply_full, apply_live, create_card, due_jobs, initial_board, set_levels, state_sent, CardRead, Job, Levels, StateEvent};
use crate::tasks::vtodo::Patch;

const ROOM: &str = "!board:example.com";
const ANNA: &str = "@anna:example.com";
const BO: &str = "@bo:example.com";
const FAR: i64 = i64::MAX / 2;

#[derive(Default)]
struct Room {
    n: u32,
    state: HashMap<(String, String), (String, Value, String)>,
}

impl Room {
    fn put(&mut self, sender: &str, kind: &str, key: &str, content: Value) -> StateEvent {
        self.n += 1;
        let id = format!("$e{}", self.n);
        let replaces = self.state.get(&(kind.into(), key.into())).map(|x| x.0.clone());
        self.state.insert((kind.into(), key.into()), (id.clone(), content.clone(), sender.to_string()));
        StateEvent { kind: kind.into(), state_key: key.into(), event_id: id, sender: sender.into(), ts: chrono::Utc::now().timestamp_millis() + i64::from(self.n), content, replaces }
    }

    /// What a user's writer sends now (state events only).
    fn flush(&mut self, u: &User) -> Vec<StateEvent> {
        let (jobs, _) = due_jobs(&u.conn, u.list, FAR).unwrap();
        let mut evs = Vec::new();
        for j in jobs {
            if let Job::State { entry, event_type, state_key, content, sent_on, base, taken } = j {
                let ev = self.put(u.me, event_type, &state_key, content);
                state_sent(&u.conn, entry, &ev.event_id, sent_on.as_deref(), &base, &taken, 0).unwrap();
                evs.push(ev);
            }
        }
        evs
    }

    fn full(&self) -> Vec<StateEvent> {
        self.state
            .iter()
            .map(|((k, s), (id, c, by))| StateEvent { kind: k.clone(), state_key: s.clone(), event_id: id.clone(), sender: by.clone(), ts: 1, content: c.clone(), replaces: None })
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
        let conn = open_test_db();
        let list = shared::create_list(&conn, "main", ROOM, me, "Board").unwrap().unwrap();
        set_levels(&conn, list, &Levels { me: level, ..Levels::default() }, Some(2)).unwrap();
        User { conn, list, me }
    }

    fn see(&self, evs: &[StateEvent]) -> bool {
        let mut send = false;
        for e in evs {
            send |= apply_live(&self.conn, self.list, e).unwrap().send;
        }
        send
    }

    fn board(&self) -> board::BoardView {
        board::load(&self.conn, self.list).unwrap().unwrap()
    }

    fn card(&self, title: &str) -> board::Card {
        self.board().cards.into_iter().find(|c| c.task.title == title).unwrap_or_else(|| panic!("no card {title}"))
    }
}

fn title(t: &str) -> Patch {
    Patch { title: Some(t.into()), ..Patch::default() }
}

fn board_of_two() -> (Room, User, User) {
    let mut room = Room::default();
    let (anna, bo) = (User::new(ANNA, 100), User::new(BO, 0));
    let ev = room.put(ANNA, shared::BOARD_EVENT, "", initial_board("Release", None));
    anna.see(&[ev]);
    apply_full(&bo.conn, bo.list, &room.full(), 5).unwrap();
    (room, anna, bo)
}

/// Both users' writers send until nothing is left; everyone sees everything.
fn settle(room: &mut Room, users: &[&User]) {
    for _ in 0..10 {
        let mut evs = Vec::new();
        for u in users {
            evs.extend(room.flush(u));
        }
        if evs.is_empty() {
            return;
        }
        for u in users {
            u.see(&evs);
        }
    }
    panic!("the board did not settle");
}

#[test]
fn members_see_the_labels_milestone_and_number_a_manager_set() {
    let (mut room, anna, bo) = board_of_two();
    // Only managers change the definitions.
    let labels = with_labels(None, &[LabelInput { id: None, name: "Bug".into(), color: Some("red".into()) }]).unwrap();
    assert_eq!(save(&bo.conn, "u", bo.list, &labels, "labels").unwrap(), Err(TaskError::ReadOnly));
    save(&anna.conn, "u", anna.list, &labels, "labels").unwrap().unwrap();
    let stored = board::stored_layout(&anna.conn, anna.list).unwrap().flatten();
    let ms = with_milestones(stored.as_deref(), &[MilestoneInput { id: None, name: "0.15".into(), date: Some("2027-01-15".into()), state: None }]).unwrap();
    save(&anna.conn, "u", anna.list, &ms, "milestones").unwrap().unwrap();
    let id = create_card(&anna.conn, anna.list, &title("Fix login"), None).unwrap().unwrap();
    assert_eq!(anna.card("Fix login").task.number, Some(1), "numbered when made");
    let defs = anna.board().marks;
    let (bug, m15) = (defs.labels[0].id.clone(), defs.milestones[0].id.clone());
    set_card(&anna.conn, &id, Some(std::slice::from_ref(&bug)), Some(Some(&m15))).unwrap().unwrap();
    settle(&mut room, &[&anna, &bo]);

    // Bo sees them in Rave, and other clients in the card's state.
    let b = bo.board();
    assert_eq!(b.marks.labels.iter().map(|l| (l.name.as_str(), l.color.as_str())).collect::<Vec<_>>(), [("Bug", "red")]);
    assert_eq!(b.marks.milestones.iter().map(|m| (m.name.as_str(), m.date.as_deref())).collect::<Vec<_>>(), [("0.15", Some("2027-01-15"))]);
    let card = bo.card("Fix login");
    assert_eq!((card.task.number, card.task.labels.clone(), card.task.milestone.clone()), (Some(1), vec![bug.clone()], Some(m15.clone())));
    let content = room.state.iter().find(|((k, _), _)| k.as_str() == shared::CARD_EVENT).map(|(_, (_, c, _))| c.clone()).unwrap();
    assert_eq!((content["number"].clone(), content["labels"].clone(), content["milestone"].clone()), (json!(1), json!([bug]), json!(m15)));
    let board_ev = &room.state[&(shared::BOARD_EVENT.to_string(), String::new())].1;
    assert_eq!(board_ev["milestones"][0]["name"], "0.15");
    assert_eq!(board_ev["columns"].as_array().unwrap().len(), 3, "the columns stay");

    // Search by milestone for Bo.
    let f = store::Filter { status: Some("all".into()), q: Some("milestone:0.15".into()), ..Default::default() };
    assert_eq!(store::tasks(&bo.conn, &f).unwrap().len(), 1);

    // Cleared: the keys go from the card.
    let bo_id = bo.card("Fix login").task.id;
    set_card(&bo.conn, &bo_id, Some(&[]), Some(None)).unwrap().unwrap();
    settle(&mut room, &[&anna, &bo]);
    let card = anna.card("Fix login");
    assert!(card.task.labels.is_empty() && card.task.milestone.is_none());
}

#[test]
fn two_cards_numbered_alike_at_once_get_numbers_of_their_own() {
    let (mut room, anna, bo) = board_of_two();
    create_card(&anna.conn, anna.list, &title("Anna's"), None).unwrap().unwrap();
    create_card(&bo.conn, bo.list, &title("Bo's"), None).unwrap().unwrap();
    assert_eq!((anna.card("Anna's").task.number, bo.card("Bo's").task.number), (Some(1), Some(1)), "neither saw the other's");
    settle(&mut room, &[&anna, &bo]);
    for u in [&anna, &bo] {
        let mut n: Vec<i64> = u.board().cards.iter().filter_map(|c| c.task.number).collect();
        n.sort();
        assert_eq!(n, [1, 2], "{}", u.me);
    }
    assert_eq!(anna.card("Bo's").task.number, bo.card("Bo's").task.number);
    // The next card goes above both.
    create_card(&anna.conn, anna.list, &title("Third"), None).unwrap().unwrap();
    assert_eq!(anna.card("Third").task.number, Some(3));
}

#[test]
fn cards_without_numbers_and_hostile_definitions() {
    let mut room = Room::default();
    let anna = User::new(ANNA, 100);
    let hostile = json!({"format": 1, "title": "B", "columns": [{"id": "todo", "name": "", "role": "todo"}],
        "labels": [{"id": "ok", "name": "Fine", "color": "url(javascript:x)"}, {"id": "no no", "name": "Bad", "color": "red"}],
        "milestones": [{"id": "m1", "name": "x".repeat(500)}, {"id": "m2", "name": "1.0", "state": "released", "date": "2027-13-40"}]});
    room.put(BO, shared::BOARD_EVENT, "", hostile);
    // A card of Anna's made before numbers, and one another app made.
    room.put(ANNA, shared::CARD_EVENT, "aaaaaaaaaaaaaaaa", json!({"title": "Old", "created_by": ANNA, "created_ts": 5, "labels": ["ok", "ok", "x y"], "milestone": "m2", "number": -1}));
    room.put(BO, shared::CARD_EVENT, "bbbbbbbbbbbbbbbb", json!({"title": "Other app", "created_ts": 6}));
    room.put(BO, shared::CARD_EVENT, "cccccccccccccccc", json!({"title": "Bo's", "created_by": BO, "created_ts": 7}));
    apply_full(&anna.conn, anna.list, &room.full(), 5).unwrap();
    let b = anna.board();
    assert_eq!(b.marks.labels.iter().map(|l| (l.id.as_str(), l.color.as_str())).collect::<Vec<_>>(), [("ok", "gray")]);
    assert_eq!(b.marks.milestones.iter().map(|m| (m.id.as_str(), m.date.clone())).collect::<Vec<_>>(), [("m2", None)]);
    let old = anna.card("Old");
    assert_eq!((old.task.labels.clone(), old.task.milestone.clone()), (vec!["ok".to_string()], Some("m2".to_string())));
    // Anna's Rave numbers her own card, and (as a manager) the other app's; Bo's is Bo's to number.
    let evs = room.flush(&anna);
    let numbered: HashMap<String, Value> = evs.iter().filter(|e| e.kind == shared::CARD_EVENT).map(|e| (e.state_key.clone(), e.content["number"].clone())).collect();
    assert_eq!(numbered.len(), 2);
    assert_eq!((numbered["aaaaaaaaaaaaaaaa"].clone(), numbered["bbbbbbbbbbbbbbbb"].clone()), (json!(1), json!(2)), "in the order made");
    assert_eq!(evs[0].content["labels"], json!(["ok", "ok", "x y"]), "the rest of the card stays as it was");
    anna.see(&evs);
    assert_eq!(anna.card("Bo's").task.number, None);
}

#[test]
fn a_kept_board_keeps_labels_milestones_and_numbers() {
    let (mut room, anna, bo) = board_of_two();
    let labels = with_labels(None, &[LabelInput { id: None, name: "Bug".into(), color: Some("red".into()) }]).unwrap();
    save(&anna.conn, "u", anna.list, &labels, "labels").unwrap().unwrap();
    let stored = board::stored_layout(&anna.conn, anna.list).unwrap().flatten();
    let ms = with_milestones(stored.as_deref(), &[MilestoneInput { id: None, name: "0.15".into(), date: None, state: None }]).unwrap();
    save(&anna.conn, "u", anna.list, &ms, "milestones").unwrap().unwrap();
    let id = create_card(&anna.conn, anna.list, &title("Keep"), None).unwrap().unwrap();
    let defs = anna.board().marks;
    set_card(&anna.conn, &id, Some(&[defs.labels[0].id.clone()]), Some(Some(&defs.milestones[0].id))).unwrap().unwrap();
    settle(&mut room, &[&anna, &bo]);
    let kept = shared::detach(&bo.conn, bo.list).unwrap().unwrap();
    let v = board::load(&bo.conn, kept).unwrap().unwrap();
    assert_eq!((v.marks.labels.len(), v.marks.milestones.len()), (1, 1));
    let c = &v.cards[0].task;
    assert_eq!((c.number, c.labels.len(), c.milestone.is_some()), (Some(1), 1, true));
    let raw = store::stored(&bo.conn, &c.id).unwrap().unwrap().raw;
    assert_eq!(vtodo::parse(&raw, chrono_tz::UTC).unwrap().categories, ["Bug"], "a list of Rave's own keeps labels as categories");
    assert!(matches!(shared::read_card(&json!({"title": "T", "labels": ["a"]})), CardRead::Card(_)));
}

#[test]
fn labels_set_while_a_new_cards_first_event_is_sent_go_out_too() {
    let (mut room, anna, bo) = board_of_two();
    let labels = with_labels(None, &[LabelInput { id: None, name: "Bug".into(), color: Some("red".into()) }]).unwrap();
    save(&anna.conn, "u", anna.list, &labels, "labels").unwrap().unwrap();
    let stored = board::stored_layout(&anna.conn, anna.list).unwrap().flatten();
    let ms = with_milestones(stored.as_deref(), &[MilestoneInput { id: None, name: "0.15".into(), date: None, state: None }]).unwrap();
    save(&anna.conn, "u", anna.list, &ms, "milestones").unwrap().unwrap();
    settle(&mut room, &[&anna, &bo]);
    let defs = anna.board().marks;
    let (bug, m15) = (defs.labels[0].id.clone(), defs.milestones[0].id.clone());

    // create_task with assignees, labels and a milestone: the card goes out
    // numbered and assigned, and the labels and milestone set while its
    // first event travels follow it.
    let id = shared::create_card_for(&anna.conn, anna.list, &title("Fix login"), None, &[BO.to_string()]).unwrap().unwrap();
    let (jobs, _) = due_jobs(&anna.conn, anna.list, FAR).unwrap();
    set_card(&anna.conn, &id, Some(std::slice::from_ref(&bug)), Some(Some(&m15))).unwrap().unwrap();
    let mut evs = Vec::new();
    for j in jobs {
        if let Job::State { entry, event_type, state_key, content, sent_on, base, taken } = j {
            let ev = room.put(ANNA, event_type, &state_key, content);
            state_sent(&anna.conn, entry, &ev.event_id, sent_on.as_deref(), &base, &taken, 0).unwrap();
            evs.push(ev);
        }
    }
    anna.see(&evs);
    bo.see(&evs);
    settle(&mut room, &[&anna, &bo]);
    let card = bo.card("Fix login");
    assert_eq!(card.task.number, Some(1));
    assert_eq!(card.task.assignees, [BO]);
    assert_eq!((card.task.labels.clone(), card.task.milestone.clone()), (vec![bug], Some(m15)));
}

/// Links between cards (`crate::tasks::links`) on a shared board.
#[test]
fn a_link_one_member_makes_is_seen_by_the_other() {
    use crate::tasks::links::{self, LinkInput};
    let (mut room, anna, bo) = board_of_two();
    let fix = create_card(&anna.conn, anna.list, &title("Fix login"), None).unwrap().unwrap();
    create_card(&anna.conn, anna.list, &title("Ship it"), None).unwrap().unwrap();
    settle(&mut room, &[&anna, &bo]);

    // Anna marks #1 as blocking #2: card #2 carries it, by number.
    links::set_on_board(&anna.conn, &fix, &[LinkInput { kind: "blocks".into(), card: 2 }]).unwrap().unwrap();
    settle(&mut room, &[&anna, &bo]);
    let ship_key = room.state.iter().find(|((k, _), (_, c, _))| k.as_str() == shared::CARD_EVENT && c["title"] == "Ship it").map(|((_, s), _)| s.clone()).unwrap();
    assert_eq!(room.state[&(shared::CARD_EVENT.to_string(), ship_key.clone())].1["links"], json!([{"type": "blocked_by", "card": 1}]));
    let ship = bo.card("Ship it").task;
    assert!(ship.blocked, "Bo sees it blocked");
    assert_eq!((ship.links[0].kind.as_str(), ship.links[0].card, ship.links[0].title.as_str()), ("blocked_by", 1, "Fix login"));
    assert_eq!(bo.card("Fix login").task.links[0].kind, "blocks");

    // #1 done: #2 no longer blocked.
    let bo_fix = bo.card("Fix login").task.id;
    shared::update_card(&bo.conn, &bo_fix, &Patch { completed: Some(true), ..Patch::default() }).unwrap().unwrap();
    settle(&mut room, &[&anna, &bo]);
    assert!(!anna.card("Ship it").task.blocked);

    // Another app's junk in a card's links is left out; the card stays.
    let ev = room.put(BO, shared::CARD_EVENT, &ship_key, json!({"title": "Ship it", "number": 2, "links": [{"type": "blocked_by", "card": 1}, {"type": "x", "card": 1}, {"type": "related", "card": -4}, "junk"]}));
    anna.see(&[ev]);
    assert_eq!(anna.card("Ship it").task.links.len(), 1);

    // Leaving the board: the list kept holds the link as RELATED-TO.
    let kept = shared::detach(&bo.conn, bo.list).unwrap().unwrap();
    let v = board::load(&bo.conn, kept).unwrap().unwrap();
    let ship = v.cards.iter().find(|c| c.task.title == "Ship it").unwrap().task.clone();
    let fix = v.cards.iter().find(|c| c.task.title == "Fix login").unwrap().task.clone();
    assert_eq!(ship.links.iter().map(|l| (l.kind.as_str(), l.card)).collect::<Vec<_>>(), [("blocked_by", 1)]);
    let raw = store::stored(&bo.conn, &ship.id).unwrap().unwrap().raw;
    assert_eq!(vtodo::parse(&raw, chrono_tz::UTC).unwrap().links, [("blocked_by".to_string(), fix.uid.clone())]);
}

/// Card and board changes waiting in a user's outbox (notices aside).
fn queued(u: &User) -> i64 {
    u.conn.query_row("SELECT COUNT(*) FROM board_outbox WHERE list_id = ?1 AND kind != 'notice'", [u.list], |r| r.get(0)).unwrap()
}

#[test]
fn a_number_near_the_top_does_not_start_a_renumbering_loop() {
    let (mut room, anna, bo) = board_of_two();
    create_card(&anna.conn, anna.list, &title("First"), None).unwrap().unwrap();
    settle(&mut room, &[&anna, &bo]);
    // Bo's client numbers a card 1e9 and dates it before everything.
    let evil = room.put(BO, shared::CARD_EVENT, "eeeeeeeeeeeeeeee", json!({"title": "Evil", "created_by": BO, "created_ts": 1, "number": MAX_NUMBER}));
    assert!(!anna.see(&[evil]), "nothing of Anna's to renumber");
    assert_eq!(anna.card("Evil").task.number, Some(MAX_NUMBER), "shown as it is");
    // New cards go on from the board's own numbers, and settle.
    create_card(&anna.conn, anna.list, &title("Second"), None).unwrap().unwrap();
    create_card(&anna.conn, anna.list, &title("Third"), None).unwrap().unwrap();
    settle(&mut room, &[&anna, &bo]);
    assert_eq!((anna.card("Second").task.number, anna.card("Third").task.number), (Some(2), Some(3)));
    assert_eq!(queued(&anna), 0);

    // Bo's client then takes #2 for its card, again dated first: the card
    // whose event came first (Anna's) keeps it; Anna's Rave queues nothing.
    let steal = room.put(BO, shared::CARD_EVENT, "eeeeeeeeeeeeeeee", json!({"title": "Evil", "created_by": BO, "created_ts": 1, "number": 2}));
    assert!(!anna.see(&[steal]));
    assert_eq!(anna.card("Second").task.number, Some(2));
    assert_eq!(queued(&anna), 0);
}

#[test]
fn numbers_at_the_top_go_on_from_the_lowest_free_one() {
    let (mut room, anna, bo) = board_of_two();
    create_card(&anna.conn, anna.list, &title("First"), None).unwrap().unwrap();
    settle(&mut room, &[&anna, &bo]);
    let evil = room.put(BO, shared::CARD_EVENT, "eeeeeeeeeeeeeeee", json!({"title": "Evil", "created_by": BO, "created_ts": 1, "number": MAX_NUMBER}));
    anna.see(&[evil]);
    // A board whose top reached the highest number (as one noted before the
    // fix): the next card takes the lowest number no card has.
    anna.conn.execute("UPDATE task_lists SET top_number = ?2 WHERE id = ?1", rusqlite::params![anna.list, MAX_NUMBER]).unwrap();
    assert_eq!(next_number(&anna.conn, anna.list).unwrap(), 2);
    create_card(&anna.conn, anna.list, &title("Second"), None).unwrap().unwrap();
    assert_eq!(anna.card("Second").task.number, Some(2));
    assert_eq!(next_number(&anna.conn, anna.list).unwrap(), 3);

    // A card of Anna's sharing 1e9 with Bo's earlier one is renumbered
    // once, to a free number, and the board settles.
    anna.conn.execute("UPDATE task_lists SET top_number = 0 WHERE id = ?1", [anna.list]).unwrap();
    let id = create_card(&anna.conn, anna.list, &title("Clash"), None).unwrap().unwrap();
    let card = shared::card_ref(&anna.conn, &id).unwrap().unwrap().2;
    let mut p = Map::new();
    p.insert("number".into(), json!(MAX_NUMBER));
    shared::queue_card_fields(&anna.conn, anna.list, &card, p).unwrap();
    settle(&mut room, &[&anna, &bo]);
    let n = anna.card("Clash").task.number.unwrap();
    assert!(n < 10, "renumbered low: {n}");
    assert_eq!(anna.card("Evil").task.number, Some(MAX_NUMBER));
    assert_eq!(queued(&anna), 0);
}

#[test]
fn a_change_of_labels_keeps_labels_set_meanwhile() {
    let (mut room, anna, bo) = board_of_two();
    let labels = with_labels(None, &[LabelInput { id: None, name: "Bug".into(), color: None }, LabelInput { id: None, name: "UI".into(), color: None }, LabelInput { id: None, name: "Docs".into(), color: None }]).unwrap();
    save(&anna.conn, "u", anna.list, &labels, "labels").unwrap().unwrap();
    create_card(&anna.conn, anna.list, &title("Fix login"), None).unwrap().unwrap();
    settle(&mut room, &[&anna, &bo]);
    let defs = anna.board().marks;
    let id = |n: &str| defs.labels.iter().find(|l| l.name == n).unwrap().id.clone();
    // Bo labels it Bug; Anna, from a view without that, adds UI.
    set_card(&bo.conn, &bo.card("Fix login").task.id, Some(&[id("Bug")]), None).unwrap().unwrap();
    settle(&mut room, &[&anna, &bo]);
    let anna_id = anna.card("Fix login").task.id;
    set_card_ids(&anna.conn, &anna_id, Some(&LabelIds::Change { add: vec![id("UI")], remove: vec![id("Docs")] }), None).unwrap().unwrap();
    settle(&mut room, &[&anna, &bo]);
    assert_eq!(bo.card("Fix login").task.labels, [id("Bug"), id("UI")]);
    // Taking one away leaves the rest.
    set_card_ids(&anna.conn, &anna_id, Some(&LabelIds::Change { add: vec![], remove: vec![id("Bug")] }), None).unwrap().unwrap();
    settle(&mut room, &[&anna, &bo]);
    assert_eq!(bo.card("Fix login").task.labels, [id("UI")]);
    assert_eq!(LabelIds::All(vec!["x".into()]).apply(&["y".to_string()]), ["x"]);
}
