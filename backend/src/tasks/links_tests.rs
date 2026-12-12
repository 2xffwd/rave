//! Links between cards: what other members' cards may hold, and on a list of
//! Rave's own: both sides shown, kept once (as RELATED-TO), blocked while
//! the blocker is open, removed from whichever card holds them. Shared
//! boards: `marks_board_tests.rs` (its stand-in room).

use std::sync::Arc;
use std::time::Duration;

use super::*;
use crate::tasks::vtodo::Patch;
use crate::tasks::{create_with, move_to, update_with};

const USER: &str = "0f1e2d3c4b5a69788796a5b4c3d2e1f00f1e2d3c4b5a69788796a5b4c3d2e1f0";

#[test]
fn a_cards_links_from_others_are_checked() {
    let v = json!([
        {"type": "blocked_by", "card": 12},
        {"type": "blocked_by", "card": 12},
        {"type": "blocks", "card": 0},
        {"type": "blocks", "card": "3"},
        {"type": "depends", "card": 4},
        {"type": "related", "card": super::super::marks::MAX_NUMBER + 1},
        "#5",
        {"type": "related", "card": 5, "note": "kept as a link"},
    ]);
    assert_eq!(
        card_links(Some(&v)),
        [Stored { kind: BLOCKED_BY.into(), card: Some(12), uid: None }, Stored { kind: RELATED.into(), card: Some(5), uid: None }]
    );
    assert!(card_links(Some(&json!("blocks #3"))).is_empty());
    assert!(card_links(None).is_empty());
    let many: Vec<Value> = (1..=80).map(|n| json!({"type": "related", "card": n})).collect();
    assert_eq!(card_links(Some(&Value::Array(many))).len(), MAX_CARD_LINKS);
    // Junk in a card's links never makes the card unreadable.
    for junk in [json!("x"), json!(7), json!({"type": "blocks"}), json!([null, [], {"card": 1}])] {
        let c = crate::tasks::shared::read_card(&json!({"title": "T", "links": junk}));
        let crate::tasks::shared::CardRead::Card(f) = c else { panic!("{c:?}") };
        assert!(f.links.is_empty());
    }
    assert_eq!(card_json(&[]), Value::Null);
    assert_eq!(read_stored("not json"), Vec::<Stored>::new());
    assert_eq!(read_stored(r#"[{"type":"x","card":1},{"type":"related"},{"type":"related","uid":"u"}]"#).len(), 1);
}

fn pool() -> (tempfile::TempDir, Arc<db::pool::DbPoolManager>) {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().to_string_lossy().to_string();
    crate::auth::user_data::provision_user_data(&dir, USER).unwrap();
    (tmp, Arc::new(db::pool::DbPoolManager::new(dir, 2, Duration::from_secs(600), 10)))
}

fn none() -> Backends<'static> {
    Backends { caldav: None, google: None }
}

fn title(t: &str) -> Patch {
    Patch { title: Some(t.into()), ..Patch::default() }
}

/// All of a task's links (as agents set them).
async fn set(b: &Backends<'_>, pool: &db::pool::DbPoolManager, user: &str, id: &str, want: &[LinkInput]) -> Result<TaskView, TaskError> {
    super::set(b, pool, user, id, &LinksWant::All(want.to_vec())).await
}

async fn change(b: &Backends<'_>, pool: &db::pool::DbPoolManager, id: &str, add: &[LinkInput], remove: &[LinkInput]) -> Result<TaskView, TaskError> {
    super::set(b, pool, USER, id, &LinksWant::Change { add: add.to_vec(), remove: remove.to_vec() }).await
}

fn link(kind: &str, card: i64) -> LinkInput {
    LinkInput { kind: kind.into(), card }
}

async fn task(pool: &db::pool::DbPoolManager, id: &str) -> TaskView {
    let id = id.to_string();
    db::pool::with_user_db(pool, USER, move |c| store::task(c, &id)).await.unwrap().unwrap()
}

async fn todo(pool: &db::pool::DbPoolManager, id: &str) -> vtodo::Todo {
    let id = id.to_string();
    let raw = db::pool::with_user_db(pool, USER, move |c| store::stored(c, &id)).await.unwrap().unwrap().raw;
    vtodo::parse(&raw, chrono_tz::UTC).unwrap()
}

fn shown(t: &TaskView) -> Vec<(String, i64)> {
    t.links.iter().map(|l| (l.kind.clone(), l.card)).collect()
}

fn pairs(v: &[(&str, i64)]) -> Vec<(String, i64)> {
    v.iter().map(|(k, n)| (k.to_string(), *n)).collect()
}

#[tokio::test]
async fn links_on_a_list_of_raves_own() {
    let (_tmp, pool) = pool();
    let b = none();
    let list = db::pool::with_user_db(&pool, USER, store::ensure_default_list).await.unwrap();
    let login = create_with(&b, &pool, USER, list, &title("Fix login")).await.unwrap();
    let ship = create_with(&b, &pool, USER, list, &title("Ship it")).await.unwrap();
    let docs = create_with(&b, &pool, USER, list, &title("Write docs")).await.unwrap();
    assert_eq!((login.number, ship.number, docs.number), (Some(1), Some(2), Some(3)));

    // #2 is blocked by #1: both sides show it; #2 holds it as RELATED-TO.
    let t = set(&b, &pool, USER, &ship.id, &[link("blocked_by", 1), link("related", 3)]).await.unwrap();
    assert_eq!(shown(&t), pairs(&[("blocked_by", 1), ("related", 3)]));
    assert!(t.blocked);
    assert_eq!(t.links[0].title, "Fix login");
    assert_eq!(todo(&pool, &ship.id).await.links, [("blocked_by".to_string(), login.uid.clone()), ("related".to_string(), docs.uid.clone())]);
    let l = task(&pool, &login.id).await;
    assert_eq!((shown(&l), l.blocked), (pairs(&[("blocks", 2)]), false));
    assert_eq!(shown(&task(&pool, &docs.id).await), pairs(&[("related", 2)]));

    // "#1 blocks #3" from #1's panel: kept on #3 (the card that waits).
    set(&b, &pool, USER, &login.id, &[link("blocks", 2), link("blocks", 3)]).await.unwrap();
    assert!(todo(&pool, &login.id).await.links.is_empty(), "#1 holds none of its links");
    assert_eq!(todo(&pool, &docs.id).await.links, [("blocked_by".to_string(), login.uid.clone())]);
    assert!(task(&pool, &docs.id).await.blocked);

    // Done: nothing is blocked by it any more.
    update_with(&b, &pool, USER, &login.id, &Patch { completed: Some(true), ..Patch::default() }).await.unwrap();
    let s = task(&pool, &ship.id).await;
    assert!(!s.blocked && s.links[0].done);

    // Removed from #1's side: taken from the cards that hold them.
    set(&b, &pool, USER, &login.id, &[]).await.unwrap();
    assert_eq!(todo(&pool, &ship.id).await.links, [("related".to_string(), docs.uid.clone())]);
    assert!(todo(&pool, &docs.id).await.links.is_empty());
    assert!(shown(&task(&pool, &login.id).await).is_empty());

    // Checked: a card of the list, not itself, a known type.
    for (want, what) in [(link("blocks", 9), "no such card"), (link("blocks", 1), "itself"), (link("follows", 2), "a type")] {
        assert!(matches!(set(&b, &pool, USER, &login.id, &[want]).await, Err(TaskError::Invalid(_))), "{what}");
    }

    // Other apps' RELATED-TO stays; a parent link is no card link.
    let raw = db::pool::with_user_db(&pool, USER, {
        let id = ship.id.clone();
        move |c| store::stored(c, &id)
    })
    .await
    .unwrap()
    .unwrap()
    .raw;
    let with_sibling = raw.replace("END:VTODO", "RELATED-TO;RELTYPE=SIBLING:someone-else\r\nEND:VTODO");
    assert!(vtodo::parse(&with_sibling, chrono_tz::UTC).unwrap().links.len() == 1);
    let out = vtodo::apply(&with_sibling, &Patch { links: Some(Vec::new()), ..Patch::default() }, chrono::Utc::now()).unwrap();
    assert!(out.contains("RELTYPE=SIBLING:someone-else") && !out.contains("X-RAVE-RELATED"), "{out}");

    // A task moved to another list leaves its links behind.
    let other = db::pool::with_user_db(&pool, USER, |c| store::create_local_list(c, "Other", "blue")).await.unwrap().unwrap();
    let moved = move_to(&pool, USER, &ship.id, other, &Patch::default()).await.unwrap();
    assert!(moved.links.is_empty() && todo(&pool, &moved.id).await.links.is_empty());
    assert!(shown(&task(&pool, &docs.id).await).is_empty(), "nothing points at it in the old list");
}

#[test]
fn a_change_planned_on_both_sides() {
    // A graph by hand: 1 is blocked by 2 (held by 1), 3 says it blocks 1
    // (as another app may write it, held by 3).
    let node = |n: i64, stored: Vec<Stored>| Node { number: Some(n), uid: format!("u{n}"), title: format!("T{n}"), done: false, stored };
    let by_card = |k: &str, n: i64| Stored { kind: k.into(), card: Some(n), uid: None };
    let mut g = Graph { nodes: HashMap::new(), by_number: HashMap::new(), by_uid: HashMap::new() };
    for (id, n, stored) in [("a", 1, vec![by_card(BLOCKED_BY, 2)]), ("b", 2, vec![]), ("c", 3, vec![by_card(BLOCKS, 1)])] {
        g.nodes.insert(id.into(), node(n, stored));
        g.by_number.insert(n, id.into());
        g.by_uid.insert(format!("u{n}"), id.into());
    }
    let a = g.links_of("a");
    assert_eq!(a.iter().map(|l| (l.kind.as_str(), l.card)).collect::<Vec<_>>(), [(BLOCKED_BY, 2), (BLOCKED_BY, 3)]);
    assert!(blocked(&a));
    // Keep "blocked by 2", drop 3 (held by c), add "related 3" (held by a).
    let ch = plan(&g, "a", &[(BLOCKED_BY, "b".into()), (RELATED, "c".into())], false);
    assert_eq!(ch.get("c"), Some(&Vec::new()));
    assert_eq!(ch.get("a"), Some(&vec![by_card(BLOCKED_BY, 2), by_card(RELATED, 3)]));
    assert!(!ch.contains_key("b"), "an untouched card is not written");
}

#[tokio::test]
async fn a_change_of_links_keeps_links_made_meanwhile() {
    let (_tmp, pool) = pool();
    let b = none();
    let list = db::pool::with_user_db(&pool, USER, store::ensure_default_list).await.unwrap();
    let one = create_with(&b, &pool, USER, list, &title("One")).await.unwrap();
    let two = create_with(&b, &pool, USER, list, &title("Two")).await.unwrap();
    create_with(&b, &pool, USER, list, &title("Three")).await.unwrap();
    // The panel showed #1 without links; meanwhile #2 was marked as blocking it.
    set(&b, &pool, USER, &two.id, &[link("blocks", 1)]).await.unwrap();
    // Adding "related to #3" from the old view keeps that.
    let t = change(&b, &pool, &one.id, &[link("related", 3)], &[]).await.unwrap();
    assert_eq!(shown(&t), pairs(&[("blocked_by", 2), ("related", 3)]));
    // Taking one away takes only that; one no longer there is nothing.
    let t = change(&b, &pool, &one.id, &[], &[link("related", 3), link("blocks", 3), link("related", 99)]).await.unwrap();
    assert_eq!(shown(&t), pairs(&[("blocked_by", 2)]));
    // What is added is checked as before.
    assert!(matches!(change(&b, &pool, &one.id, &[link("blocks", 1)], &[]).await, Err(TaskError::Invalid(_))));
}
