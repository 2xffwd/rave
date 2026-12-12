use serde_json::json;

use super::*;
use crate::tasks::shared::{CARD_EVENT, PLACE_EVENT};

const ALEX: &str = "@alex:example.com";
const BOB: &str = "@bob:example.com";

fn item(by: &str, change: Change, card: &str, label: &str) -> Item {
    Item { by: by.into(), name: by[1..by.find(':').unwrap()].into(), agent: false, change, card: card.into(), label: label.into(), task: Some(format!("t-{card}")) }
}

#[test]
fn a_card_event_is_told_as_what_it_did() {
    let none = json!({});
    let card = json!({"title": "Plan", "number": 4});
    assert_eq!(card_change(CARD_EVENT, &none, &none, &card), Some(Change::Added));
    assert_eq!(card_change(CARD_EVENT, &card, &none, &json!({})), Some(Change::Deleted));
    assert_eq!(card_change(CARD_EVENT, &none, &none, &json!({})), None, "never there");
    assert_eq!(card_change(CARD_EVENT, &card, &none, &json!({"title": "Plan B", "number": 4})), Some(Change::Changed));
    assert_eq!(card_change(CARD_EVENT, &card, &none, &json!({"title": "Plan", "number": 4, "assignees": [BOB]})), Some(Change::Changed));
    for quiet in [json!({"title": "Plan", "number": 4, "thread": "$root"}), json!({"title": "Plan", "number": 5}), json!({"title": "Plan", "number": 4, "via": "agent"})] {
        assert_eq!(card_change(CARD_EVENT, &card, &none, &quiet), None, "{quiet}");
    }
}

#[test]
fn a_place_event_counts_when_the_column_or_archive_changes() {
    let content = json!({"title": "Plan"});
    let todo = json!({"column": "todo", "order": "a"});
    assert_eq!(card_change(PLACE_EVENT, &content, &json!({}), &todo), None, "a new card's first place");
    assert_eq!(card_change(PLACE_EVENT, &content, &todo, &json!({"column": "done", "order": "a"})), Some(Change::Moved));
    assert_eq!(card_change(PLACE_EVENT, &content, &todo, &json!({"column": "todo", "order": "b"})), None, "reordered in its column");
    assert_eq!(card_change(PLACE_EVENT, &content, &todo, &json!({"column": "todo", "order": "a", "archived": true})), Some(Change::Archived));
    assert_eq!(card_change(PLACE_EVENT, &content, &json!({"column": "todo", "archived": true}), &todo), Some(Change::Restored));
    assert_eq!(card_change("se.sensnology.rave.board", &content, &todo, &todo), None);
}

#[test]
fn agents_and_labels() {
    assert!(by_agent(&json!({"se.sensnology.rave.via": "agent"})));
    assert!(by_agent(&json!({"via": "agent"})));
    assert!(!by_agent(&json!({"via": "person"})));
    assert_eq!(card_label(&json!({"title": "Plan", "number": 42})), "#42");
    assert_eq!(card_label(&json!({"title": " Plan "})), "\u{201c}Plan\u{201d}");
    assert_eq!(card_label(&json!({})), "");
}

#[test]
fn a_bundle_sums_up_per_person_and_kind() {
    let items = vec![
        item(ALEX, Change::Moved, "c1", "#1"),
        item(BOB, Change::Added, "c9", "#9"),
        item(ALEX, Change::Moved, "c2", "#2"),
        item(ALEX, Change::Commented, "c42", "#42"),
        item(ALEX, Change::Moved, "c1", "#1"),
        item(ALEX, Change::Moved, "c3", "#3"),
        item(ALEX, Change::Commented, "c42", "#42"),
    ];
    let b = summary(&items);
    assert_eq!(b.text(), "alex moved 3 cards, commented on #42; bob added #9");
    assert_eq!(b.task, None, "several cards: the board");
    assert_eq!(b.actors[0].changes[0], Did { change: Change::Moved, count: 3, card: None });

    let mut agent = item(BOB, Change::Commented, "c9", "");
    agent.agent = true;
    let one = summary(&[item(BOB, Change::Changed, "c9", "#9"), agent]);
    assert_eq!(one.text(), "bob changed #9; bob (agent) commented on a card");
    assert_eq!(one.task.as_deref(), Some("t-c9"), "one card: that card");
}

#[test]
fn at_most_one_bundle_per_board_every_ten_minutes() {
    let mut d = Digests::default();
    let k = "user:1";
    // The first change waits a minute for the rest of its burst.
    assert_eq!(d.add(k, item(ALEX, Change::Moved, "c1", "#1"), 0), Some(GATHER_MS));
    assert_eq!(d.add(k, item(ALEX, Change::Moved, "c2", "#2"), 10_000), None, "already waiting");
    assert_eq!(d.add("user:2", item(ALEX, Change::Moved, "c1", "#1"), 10_000), Some(GATHER_MS), "another board");
    let b = d.take(k, GATHER_MS).unwrap();
    assert_eq!(b.text(), "alex moved 2 cards");
    assert_eq!(d.take(k, GATHER_MS), None, "sent");
    // The next one goes ten minutes after the last.
    assert_eq!(d.add(k, item(BOB, Change::Added, "c3", "#3"), GATHER_MS + 1_000), Some(GAP_MS - 1_000));
    assert!(d.take(k, GATHER_MS + GAP_MS).is_some());
    // After a quiet time the gather wait again.
    assert_eq!(d.add(k, item(BOB, Change::Added, "c4", "#4"), 3 * GAP_MS), Some(GATHER_MS));
}
