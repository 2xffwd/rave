//! Task changes noted for webhooks: what a write notes, how a batch
//! compares, who made it, and what gives no events.

use std::sync::Arc;
use std::time::Duration;

use serde_json::json;

use super::*;
use crate::db;
use crate::db::pool::open_test_db;
use crate::tasks::shared::{self, Levels, StateEvent, BOARD_EVENT, CARD_EVENT, PLACE_EVENT};
use crate::tasks::vtodo::Patch;
use crate::tasks::{board, store, Backends};

const USER: &str = "0a1b2c3d4e5f60718293a4b5c6d7e8f90a1b2c3d4e5f60718293a4b5c6d7e8f9";
const ANNA: &str = "@anna:example.com";
const BO: &str = "@bo:example.com";
const ROOM: &str = "!board:example.com";

fn add_hook(c: &Connection, events: &str) {
    let h = db::webhooks::Hook {
        id: "wh_tasks0001".into(),
        name: "Home".into(),
        url_sealed: vec![1],
        url_display: "https://hooks.example.com".into(),
        secret_sealed: vec![2],
        prev_secret_sealed: None,
        prev_secret_until: None,
        scopes: "tasks.read".into(),
        events: events.into(),
        options: "{}".into(),
        token_id: None,
        enabled: true,
        disabled_reason: None,
        fail_streak: 0,
        first_fail_at: None,
        last_success_at: None,
        last_error: None,
        last_attempt_at: None,
        created_at: 1,
        updated_at: 1,
    };
    db::webhooks::insert(c, &h, 5).unwrap();
}

fn pool() -> (tempfile::TempDir, Arc<db::pool::DbPoolManager>) {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().to_string_lossy().to_string();
    crate::auth::user_data::provision_user_data(&dir, USER).unwrap();
    (tmp, Arc::new(db::pool::DbPoolManager::new(dir, 2, Duration::from_secs(600), 10)))
}

async fn on<T: Send + 'static>(pool: &db::pool::DbPoolManager, f: impl FnOnce(&Connection) -> Result<T, String> + Send + 'static) -> T {
    db::pool::with_user_db(pool, USER, f).await.unwrap()
}

fn title(t: &str) -> Patch {
    Patch { title: Some(t.into()), ..Patch::default() }
}

#[tokio::test]
async fn local_changes_are_compared_once_per_batch() {
    let (_tmp, pool) = pool();
    let b = Backends { caldav: None, google: None };
    let list = on(&pool, store::ensure_default_list).await;

    // No hook takes a task event: nothing is noted.
    let t = crate::tasks::create_with(&b, &pool, USER, list, &title("Water the plants")).await.unwrap();
    assert!(!on(&pool, |c| Ok(has_changes(c))).await);

    on(&pool, |c| {
        add_hook(c, "task.created task.updated");
        Ok(())
    })
    .await;
    let n = crate::tasks::create_with(&b, &pool, USER, list, &title("Buy bulbs")).await.unwrap();
    let got = on(&pool, take).await;
    assert_eq!(got.len(), 1);
    let c = &got[0];
    assert_eq!((c.kind, c.by.as_deref(), c.task_id.as_str(), c.task.title.as_str()), (Kind::Created, Some("me"), n.id.as_str(), "Buy bulbs"));
    assert_eq!((c.list.id, c.list.kind.as_str()), (list, "local"));
    assert_eq!(c.column.as_ref().map(|c| (c.id.as_str(), c.name.as_str())), Some(("todo", "To do")));
    assert!(on(&pool, take).await.is_empty(), "taken");

    // A title change, a move to Done (status) and an assignment: one completion.
    crate::tasks::update_with(&b, &pool, USER, &t.id, &title("Water the plants twice")).await.unwrap();
    board::move_card(&b, &pool, USER, &t.id, "done", board::Spot::default()).await.unwrap();
    crate::tasks::assign(&pool, USER, &t.id, &["me".to_string()]).await.unwrap();
    let got = on(&pool, take).await;
    assert_eq!(got.len(), 1, "{got:?}");
    let c = &got[0];
    assert_eq!(c.kind, Kind::Completed);
    assert_eq!(c.changes, ["title", "column", "assignees", "completed"]);
    assert_eq!(c.previous.as_ref().unwrap().title, "Water the plants");
    assert_eq!(c.previous_column.as_ref().unwrap().id, "todo");
    assert_eq!(c.column.as_ref().unwrap().id, "done");
    assert_eq!(c.task.assignees, ["me"]);

    // Changed and changed back: nothing.
    crate::tasks::update_with(&b, &pool, USER, &n.id, &title("Buy tulips")).await.unwrap();
    crate::tasks::update_with(&b, &pool, USER, &n.id, &title("Buy bulbs")).await.unwrap();
    assert!(on(&pool, take).await.is_empty());

    // Deleted: the task as it was. Made and deleted in one batch: nothing.
    crate::tasks::delete_with(&b, &pool, USER, &n.id).await.unwrap();
    let brief = crate::tasks::create_with(&b, &pool, USER, list, &title("Brief")).await.unwrap();
    crate::tasks::delete_with(&b, &pool, USER, &brief.id).await.unwrap();
    let got = on(&pool, take).await;
    assert_eq!(got.len(), 1);
    assert_eq!((got[0].kind, got[0].task.title.as_str()), (Kind::Deleted, "Buy bulbs"));
}

#[test]
fn quiet_and_sync_changes() {
    let c = open_test_db();
    add_hook(&c, "task.updated");
    let list = store::create_local_list(&c, "Garden", "green").unwrap().unwrap();
    let zone = chrono_tz::UTC;
    let put = |id: &str, t: &str| {
        let raw = crate::tasks::vtodo::new_object(id, &title(t), chrono::Utc::now()).unwrap();
        let todo = crate::tasks::vtodo::parse(&raw, zone).unwrap();
        store::put_task(&c, id, list, &store::RemoteRef::default(), &raw, &todo, "").unwrap();
    };
    assert!(first_sync(&c, list).unwrap(), "nothing stored yet");
    {
        let _q = acting(Actor::Quiet);
        put("t1", "Rake");
    }
    assert!(!has_changes(&c), "a first load notes nothing");
    assert!(!first_sync(&c, list).unwrap());
    {
        let _s = acting(Actor::Sync);
        put("t1", "Rake the leaves");
        let got = c.query_row("SELECT by FROM task_hook_changes", [], |r| r.get::<_, String>(0)).unwrap();
        assert_eq!(got, "sync");
    }
    put("t1", "Rake all the leaves");
    let got = take(&c).unwrap();
    assert_eq!(got.len(), 1);
    assert_eq!((got[0].kind, got[0].by.as_deref(), got[0].changes.as_slice()), (Kind::Updated, Some("me"), ["title"].as_slice()), "the last writer names it");
    assert_eq!(got[0].previous.as_ref().unwrap().title, "Rake", "compared with before the first change");
    assert_eq!(actor(), Actor::Me, "the guard put the actor back");
}

fn ev(n: u32, sender: &str, kind: &str, key: &str, content: serde_json::Value) -> StateEvent {
    StateEvent { kind: kind.into(), state_key: key.into(), event_id: format!("$e{n}"), sender: sender.into(), ts: 1_800_000_000_000 + i64::from(n), content, replaces: None }
}

#[test]
fn board_changes_name_the_member() {
    const CARD: &str = "aaaaaaaaaaaaaaaa";
    let c = open_test_db();
    add_hook(&c, "task.created task.updated task.deleted");
    let list = shared::create_list(&c, "main", ROOM, ANNA, "Board").unwrap().unwrap();
    shared::set_levels(&c, list, &Levels { me: 100, ..Levels::default() }, Some(2)).unwrap();

    // Joining: the board's first read is its projection, not a change.
    let state = [
        ev(1, ANNA, BOARD_EVENT, "", shared::initial_board("Release", None)),
        ev(2, BO, CARD_EVENT, CARD, json!({"title": "Plan", "created_by": BO, "created_ts": 1_800_000_000_000_i64})),
        ev(3, BO, PLACE_EVENT, CARD, json!({"column": "todo", "order": "a0"})),
    ];
    shared::apply_full(&c, list, &state, 5).unwrap();
    assert!(!has_changes(&c));

    // Bo renames it in the room.
    let mut rename = ev(4, BO, CARD_EVENT, CARD, json!({"title": "Plan v2", "created_by": BO, "created_ts": 1_800_000_000_000_i64}));
    rename.replaces = Some("$e2".into());
    shared::apply_live(&c, list, &rename).unwrap();
    let got = take(&c).unwrap();
    assert_eq!(got.len(), 1);
    assert_eq!((got[0].kind, got[0].by.as_deref(), got[0].changes.as_slice()), (Kind::Updated, Some(BO), ["title"].as_slice()));
    assert_eq!((got[0].list.kind.as_str(), got[0].list.room.as_deref()), ("matrix", Some(ROOM)));

    // Anna adds a card here: hers ("me"), shown at once.
    let id = shared::create_card(&c, list, &title("Ship"), None).unwrap().unwrap();
    let got = take(&c).unwrap();
    assert_eq!(got.len(), 1);
    assert_eq!((got[0].kind, got[0].by.as_deref(), got[0].task_id.as_str()), (Kind::Created, Some("me"), id.as_str()));

    // Read again after a gap: Bo's move found there is his.
    let mut moved = ev(6, BO, PLACE_EVENT, CARD, json!({"column": "doing", "order": "a0"}));
    moved.replaces = Some("$e3".into());
    let again = [state[0].clone(), rename.clone(), moved];
    shared::apply_full(&c, list, &again, 6).unwrap();
    let got = take(&c).unwrap();
    let plan: Vec<_> = got.iter().filter(|g| g.task.title == "Plan v2").collect();
    assert_eq!(plan.len(), 1, "{got:?}");
    assert_eq!((plan[0].by.as_deref(), plan[0].changes.as_slice()), (Some(BO), ["column"].as_slice()));
    assert_eq!(plan[0].column.as_ref().map(|c| c.name.as_str()), Some("In progress"));
}

#[test]
fn the_users_own_renumbering_is_theirs_not_the_members() {
    const MINE: &str = "aaaaaaaaaaaaaaaa";
    const THEIRS: &str = "bbbbbbbbbbbbbbbb";
    let c = open_test_db();
    add_hook(&c, "task.created task.updated task.deleted");
    let list = shared::create_list(&c, "main", ROOM, ANNA, "Board").unwrap().unwrap();
    shared::set_levels(&c, list, &Levels { me: 100, ..Levels::default() }, Some(2)).unwrap();
    let state = [
        ev(1, ANNA, BOARD_EVENT, "", shared::initial_board("Release", None)),
        ev(5, ANNA, CARD_EVENT, MINE, json!({"title": "Mine", "created_by": ANNA, "number": 1})),
        ev(6, ANNA, PLACE_EVENT, MINE, json!({"column": "todo", "order": "a0"})),
    ];
    shared::apply_full(&c, list, &state, 5).unwrap();
    // Anna renames her card; Bo's card with her number comes in, its event
    // older than hers: her Rave renumbers hers in the same batch.
    let id: String = c.query_row("SELECT task_id FROM board_cards WHERE card_id = ?1", [MINE], |r| r.get(0)).unwrap();
    shared::update_card(&c, &id, &title("Mine v2")).unwrap().unwrap();
    let theirs = ev(2, BO, CARD_EVENT, THEIRS, json!({"title": "Theirs", "created_by": BO, "number": 1}));
    assert!(shared::apply_live(&c, list, &theirs).unwrap().send, "renumbered");
    let got = take(&c).unwrap();
    let mine = got.iter().find(|g| g.task_id == id).unwrap();
    assert_eq!((mine.by.as_deref(), mine.changes.as_slice()), (Some("me"), ["title"].as_slice()), "{got:?}");
    let theirs = got.iter().find(|g| g.task.title == "Theirs").unwrap();
    assert_eq!((theirs.kind, theirs.by.as_deref()), (Kind::Created, Some(BO)));
}

#[test]
fn changed_fields_in_order() {
    let a = Snap {
        list_id: 1,
        title: "A".into(),
        notes: String::new(),
        due: None,
        due_all_day: false,
        priority: 0,
        completed: false,
        status: None,
        column_id: None,
        order_key: "a0".into(),
        archived: false,
        assignees: vec![],
        labels: vec![],
        milestone: None,
        links: vec![],
    };
    let b = Snap { order_key: "a1".into(), due: Some("2027-01-02".into()), due_all_day: true, ..a.clone() };
    assert_eq!(changed_fields(&a, &b, None, None), ["due", "position"]);
    let col = |id: &str| ColumnRef { id: id.into(), name: String::new(), role: None };
    assert_eq!(changed_fields(&a, &b, Some(&col("x")), Some(&col("y"))), ["due", "column"], "a move is not also a position change");
}

#[tokio::test]
async fn labels_and_milestone_changes_by_name() {
    use crate::tasks::marks::{self, LabelInput, MilestoneInput};
    let (_tmp, pool) = pool();
    let b = Backends { caldav: None, google: None };
    let list = on(&pool, store::ensure_default_list).await;
    let t = crate::tasks::create_with(&b, &pool, USER, list, &title("Fix login")).await.unwrap();
    marks::set_labels(&b, &pool, USER, list, vec![LabelInput { id: None, name: "Bug".into(), color: Some("red".into()) }]).await.unwrap();
    marks::set_milestones(&pool, USER, list, vec![MilestoneInput { id: None, name: "0.15".into(), date: None, state: None }]).await.unwrap();
    on(&pool, |c| {
        add_hook(c, "task.updated");
        Ok(())
    })
    .await;

    // A label (the task's categories) and a milestone (kept in Rave): one update, by name.
    marks::set(&b, &pool, USER, &t.id, Some(&["Bug".to_string()]), None).await.unwrap();
    marks::set(&b, &pool, USER, &t.id, None, Some(Some("0.15"))).await.unwrap();
    let got = on(&pool, take).await;
    assert_eq!(got.len(), 1, "{got:?}");
    let c = &got[0];
    assert_eq!(c.changes, ["labels", "milestone"]);
    assert_eq!((c.task.labels.as_slice(), c.task.milestone.as_deref()), (["Bug".to_string()].as_slice(), Some("0.15")));
    let was = c.previous.as_ref().unwrap();
    assert!(was.labels.is_empty() && was.milestone.is_none());

    // Archive done as release (a card without a milestone; one of 0.15
    // would stay in Done): the milestone and archived.
    crate::tasks::update_with(&b, &pool, USER, &t.id, &Patch { completed: Some(true), ..Patch::default() }).await.unwrap();
    marks::set(&b, &pool, USER, &t.id, None, Some(None)).await.unwrap();
    on(&pool, take).await;
    marks::release(&pool, USER, list, "0.14", None).await.unwrap();
    let got = on(&pool, take).await;
    assert_eq!(got.len(), 1, "{got:?}");
    assert_eq!(got[0].changes, ["milestone", "archived"]);
    assert_eq!(got[0].task.milestone.as_deref(), Some("0.14"));
    assert!(got[0].previous.as_ref().unwrap().milestone.is_none());
}

#[tokio::test]
async fn link_changes_by_card_number() {
    use crate::tasks::links::{self, LinkInput};
    let (_tmp, pool) = pool();
    let b = Backends { caldav: None, google: None };
    let list = on(&pool, store::ensure_default_list).await;
    let first = crate::tasks::create_with(&b, &pool, USER, list, &title("Fix login")).await.unwrap();
    let second = crate::tasks::create_with(&b, &pool, USER, list, &title("Ship it")).await.unwrap();
    on(&pool, |c| {
        add_hook(c, "task.updated");
        Ok(())
    })
    .await;

    // #1 blocks #2: kept on #2 (the card that waits), shown by number.
    links::set(&b, &pool, USER, &first.id, &links::LinksWant::All(vec![LinkInput { kind: "blocks".into(), card: 2 }])).await.unwrap();
    let got = on(&pool, take).await;
    assert_eq!(got.len(), 1, "{got:?}");
    assert_eq!((got[0].task_id.as_str(), got[0].changes.as_slice()), (second.id.as_str(), ["links"].as_slice()));
    assert_eq!(got[0].task.links, [links::Stored { kind: "blocked_by".into(), card: Some(1), uid: None }]);
    assert!(got[0].previous.as_ref().unwrap().links.is_empty());
}
