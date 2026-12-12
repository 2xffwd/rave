//! Labels, milestones and numbers: definitions read from hostile layouts,
//! the editors' checks, categories ↔ labels, search operators, and on lists
//! of Rave's own: numbers, labels as categories, renames and a release.

use std::sync::Arc;
use std::time::Duration;

use super::*;
use crate::tasks::vtodo::Patch;
use crate::tasks::{create_with, update_with};

const USER: &str = "fedcba9876543210fedcba9876543210fedcba9876543210fedcba9876543210";

fn layout(v: Value) -> Board {
    serde_json::from_value(v).unwrap()
}

#[test]
fn definitions_from_others_are_checked() {
    let mut labels = vec![
        json!({"id": "bug", "name": " Bug ", "color": "red", "x-future": 1}),
        json!({"id": "bug", "name": "Again", "color": "blue"}),
        json!({"id": "bad id!", "name": "Bad", "color": "blue"}),
        json!({"id": "css", "name": "Css", "color": "#ff0000; background: url(x)"}),
        json!({"id": "long", "name": "x".repeat(MAX_NAME_CHARS + 1), "color": "blue"}),
        json!({"id": "ctl", "name": "a\u{7}b", "color": "blue"}),
        json!({"id": "num", "name": 5}),
        json!("text"),
    ];
    labels.extend((0..60).map(|i| json!({"id": format!("l{i}"), "name": format!("L{i}"), "color": "teal"})));
    let b = layout(json!({"columns": [{"id": "todo", "name": "", "role": "todo"}], "labels": labels, "milestones": [
        {"id": "m1", "name": "0.14", "date": "2026-12-12", "state": "released"},
        {"id": "m2", "name": "0.15", "date": "soon", "state": "shipped"},
        {"id": "m3", "name": ""},
    ]}));
    let m = Marks::of(&b);
    assert_eq!(m.labels[0].name, "Bug", "trimmed");
    assert_eq!(m.labels[0].extra.get("x-future"), Some(&json!(1)), "unknown keys kept");
    assert_eq!(m.labels[1].color, "gray", "a colour outside the palette reads as gray");
    assert!(m.label("bad id!").is_none() && m.label("long").is_none() && m.label("ctl").is_none() && m.label("num").is_none());
    assert_eq!(m.labels.len(), MAX_LABELS);
    assert_eq!(m.milestones.len(), 2);
    assert_eq!((m.milestones[0].state.as_str(), m.milestones[0].date.as_deref()), (RELEASED, Some("2026-12-12")));
    assert_eq!((m.milestones[1].state.as_str(), m.milestones[1].date.as_deref()), (OPEN, None), "an unknown state is open, a bad date none");
    assert!(m.public().labels[0].extra.is_empty(), "the API shows no unknown keys");
    assert_eq!(m.find_label("BUG").map(|l| l.id.as_str()), Some("bug"));
    assert_eq!(m.find_milestone("m2").map(|x| x.name.as_str()), Some("0.15"));
}

#[test]
fn a_cards_marks_from_others_are_checked() {
    assert_eq!(card_labels(Some(&json!(["bug", "bug", "no way", "docs"]))), Some(vec!["bug".to_string(), "docs".to_string()]));
    assert_eq!(card_labels(None), Some(Vec::new()));
    assert_eq!(card_labels(Some(&json!([1]))), None);
    assert_eq!(card_labels(Some(&json!("bug"))), None);
    assert_eq!(card_labels(Some(&json!((0..=MAX_CARD_LABELS).map(|i| format!("l{i}")).collect::<Vec<_>>()))), None);
    assert_eq!(card_milestone(Some(&json!("m1"))), Some("m1".to_string()));
    assert_eq!(card_milestone(Some(&json!("m 1"))), None);
    assert_eq!(card_milestone(Some(&json!(3))), None);
    assert_eq!(card_number(Some(&json!(12))), Some(12));
    for bad in [json!(0), json!(-3), json!(MAX_NUMBER + 1), json!("12"), json!(1.5)] {
        assert_eq!(card_number(Some(&bad)), None, "{bad}");
    }
    // On a card: bad marks are left out, the card is still read.
    let c = crate::tasks::shared::read_card(&json!({"title": "T", "labels": ["bug", "<b>"], "milestone": {"x": 1}, "number": "7"}));
    let crate::tasks::shared::CardRead::Card(f) = c else { panic!("{c:?}") };
    assert_eq!((f.labels, f.milestone, f.number), (vec!["bug".to_string()], None, None));
}

#[test]
fn the_editors_input_is_checked_and_keeps_the_rest() {
    let stored = json!({"format": 1, "columns": [{"id": "todo", "name": "", "role": "todo"}], "labels": [{"id": "bug", "name": "Bug", "color": "red", "x-k": true}], "x-board": 2}).to_string();
    let l = |id: Option<&str>, name: &str, color: &str| LabelInput { id: id.map(str::to_string), name: name.into(), color: Some(color.into()) };
    let b = with_labels(Some(&stored), &[l(Some("bug"), "Defect", "orange"), l(None, "Docs", "blue")]).unwrap();
    let m = Marks::of(&b);
    assert_eq!(m.labels.iter().map(|x| (x.name.as_str(), x.color.as_str())).collect::<Vec<_>>(), [("Defect", "orange"), ("Docs", "blue")]);
    assert_eq!(m.labels[0].id, "bug");
    assert_eq!(m.labels[0].extra.get("x-k"), Some(&json!(true)), "a label's own keys stay");
    assert!(m.labels[1].id.starts_with('l') && is_column_id(&m.labels[1].id));
    assert_eq!(b.extra.get("x-board"), Some(&json!(2)), "the board's other keys stay");
    assert_eq!(b.columns.len(), 1);
    assert_eq!(renamed(&Marks::of_stored(Some(&stored)), &m), [("Bug".to_string(), "Defect".to_string())]);
    assert_eq!(with_labels(Some(&stored), &[l(None, "A", "blue"), l(None, "a", "red")]), Err("name"), "names differ in more than case");
    assert_eq!(with_labels(Some(&stored), &[l(None, "A", "magenta")]), Err("color"));
    assert_eq!(with_labels(Some(&stored), &[l(Some("nope"), "A", "blue")]), Err("label_id"));
    assert_eq!(with_labels(Some(&stored), &[l(None, " ", "blue")]), Err("name"));
    assert_eq!(with_labels(Some(&stored), &(0..=MAX_LABELS).map(|i| l(None, &format!("L{i}"), "blue")).collect::<Vec<_>>()), Err("labels"));
    let ms = |name: &str, date: Option<&str>, state: Option<&str>| MilestoneInput { id: None, name: name.into(), date: date.map(str::to_string), state: state.map(str::to_string) };
    let b = with_milestones(None, &[ms("0.14", Some("2026-12-12"), Some("released")), ms("0.15", None, None)]).unwrap();
    let m = Marks::of(&b);
    assert_eq!(m.milestones.iter().map(|x| (x.name.as_str(), x.state.as_str())).collect::<Vec<_>>(), [("0.14", RELEASED), ("0.15", OPEN)]);
    assert_eq!(b.columns, Board::default().columns, "a list without a layout gets the default columns");
    assert_eq!(with_milestones(None, &[ms("0.14", Some("12/12"), None)]), Err("date"));
    assert_eq!(with_milestones(None, &[ms("0.14", None, Some("done"))]), Err("state"));
}

#[test]
fn categories_and_labels() {
    let b = layout(json!({"columns": [], "labels": [{"id": "bug", "name": "Bug", "color": "red"}, {"id": "docs", "name": "Docs", "color": "blue"}]}));
    let m = Marks::of(&b);
    let cats = vec!["bug".to_string(), "Home".to_string()];
    assert_eq!(m.labels_of_categories(&cats), ["bug"], "any case");
    assert_eq!(m.categories_with(&cats, &["docs".to_string()]), ["Home", "Docs"], "other categories stay, label names follow");
    assert_eq!(m.categories_with(&cats, &[]), ["Home"]);
    assert_eq!(rename_category(&["Bug".to_string(), "defect".to_string()], "bug", "Defect"), ["Defect"]);
    assert_eq!(m.pick_labels(&["DOCS".into(), "bug".into(), "docs".into()]), Ok(vec!["docs".to_string(), "bug".to_string()]));
    assert_eq!(m.pick_labels(&["nope".into()]), Err("nope".to_string()));
}

#[test]
fn search_operators() {
    let q = Query::parse("Login label:bug milestone:\"Release 1\" #12 fix");
    assert_eq!(q.words, ["login", "fix"]);
    assert_eq!((q.labels.as_slice(), q.milestone.as_deref(), q.number), (["bug".to_string()].as_slice(), Some("Release 1"), Some(12)));
    assert_eq!(Query::parse("#x label:").words, ["#x", "label:"], "not operators: words");
    let b = layout(json!({"columns": [], "labels": [{"id": "bug", "name": "Bug", "color": "red"}],
        "milestones": [{"id": "m1", "name": "Release 1", "state": "open"}, {"id": "m2", "name": "0.13", "state": "released"}]}));
    let m = Marks::of(&b);
    let bug = vec!["bug".to_string()];
    assert!(q.matches(&m, &bug, Some("m1"), Some(12)));
    assert!(!q.matches(&m, &bug, Some("m2"), Some(12)));
    assert!(!q.matches(&m, &[], Some("m1"), Some(12)));
    assert!(!q.matches(&m, &bug, Some("m1"), Some(13)));
    assert!(Query::parse("milestone:open").matches(&m, &[], Some("m1"), None));
    assert!(!Query::parse("milestone:open").matches(&m, &[], Some("m2"), None));
    assert!(Query::parse("milestone:none").matches(&m, &[], None, None));
    assert!(Query::parse("milestone:none").matches(&m, &[], Some("gone"), None), "a milestone the board no longer has is none");
    assert!(!Query::parse("label:nope").matches(&m, &bug, None, None));
}

fn pool() -> (tempfile::TempDir, Arc<db::pool::DbPoolManager>) {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().to_string_lossy().to_string();
    crate::auth::user_data::provision_user_data(&dir, USER).unwrap();
    let pool = Arc::new(db::pool::DbPoolManager::new(dir, 2, Duration::from_secs(600), 10));
    (tmp, pool)
}

fn none() -> Backends<'static> {
    Backends { caldav: None, google: None }
}

fn title(t: &str) -> Patch {
    Patch { title: Some(t.into()), ..Patch::default() }
}

async fn raw_of(pool: &db::pool::DbPoolManager, id: &str) -> String {
    let id = id.to_string();
    db::pool::with_user_db(pool, USER, move |c| store::stored(c, &id)).await.unwrap().unwrap().raw
}

async fn categories_of(pool: &db::pool::DbPoolManager, id: &str) -> Vec<String> {
    vtodo::parse(&raw_of(pool, id).await, chrono_tz::UTC).unwrap().categories
}

#[tokio::test]
async fn a_list_of_raves_own_numbers_labels_and_releases() {
    let (_tmp, pool) = pool();
    let b = none();
    let list = db::pool::with_user_db(&pool, USER, store::ensure_default_list).await.unwrap();
    let a = create_with(&b, &pool, USER, list, &title("Fix login")).await.unwrap();
    let c = create_with(&b, &pool, USER, list, &title("Write docs")).await.unwrap();
    assert_eq!((a.number, c.number), (Some(1), Some(2)), "numbered in the order made");

    // A task's category "bug" is the Bug label once there is one.
    update_with(&b, &pool, USER, &a.id, &Patch { categories: Some(vec!["bug".into(), "Home".into()]), ..Patch::default() }).await.unwrap();
    let input = vec![
        LabelInput { id: None, name: "Bug".into(), color: Some("red".into()) },
        LabelInput { id: None, name: "Docs".into(), color: Some("blue".into()) },
    ];
    let view = set_labels(&b, &pool, USER, list, input).await.unwrap();
    let (bug, docs) = (view.marks.labels[0].id.clone(), view.marks.labels[1].id.clone());
    assert_eq!(view.cards.iter().find(|k| k.task.id == a.id).unwrap().task.labels, std::slice::from_ref(&bug), "an existing category became the label");

    // Setting labels writes the categories: other categories stay.
    let t = set(&b, &pool, USER, &a.id, Some(&["Docs".to_string(), bug.clone()]), None).await.unwrap();
    assert_eq!(t.labels, [bug.clone(), docs.clone()]);
    assert_eq!(categories_of(&pool, &a.id).await, ["Home", "Docs", "Bug"]);
    assert!(matches!(set(&b, &pool, USER, &a.id, Some(&["Nope".to_string()]), None).await, Err(TaskError::Invalid(_))));

    // Renaming a label renames the category in the tasks.
    let input = vec![
        LabelInput { id: Some(bug.clone()), name: "Defect".into(), color: Some("red".into()) },
        LabelInput { id: Some(docs.clone()), name: "Docs".into(), color: Some("blue".into()) },
    ];
    let view = set_labels(&b, &pool, USER, list, input).await.unwrap();
    let mut got = view.cards.iter().find(|k| k.task.id == a.id).unwrap().task.labels.clone();
    got.sort();
    let mut want = vec![bug.clone(), docs.clone()];
    want.sort();
    assert_eq!(got, want);
    assert_eq!(categories_of(&pool, &a.id).await, ["Home", "Docs", "Defect"]);

    // Milestones: planned, then released with Archive done as release.
    let view = set_milestones(&pool, USER, list, vec![MilestoneInput { id: None, name: "0.15".into(), date: None, state: None }]).await.unwrap();
    let m15 = view.marks.milestones[0].id.clone();
    let t = set(&b, &pool, USER, &c.id, None, Some(Some("0.15"))).await.unwrap();
    assert_eq!(t.milestone.as_deref(), Some(m15.as_str()));
    update_with(&b, &pool, USER, &a.id, &Patch { completed: Some(true), ..Patch::default() }).await.unwrap();
    // Done, but planned for 0.15: it stays in Done when 0.14 is released.
    let d = create_with(&b, &pool, USER, list, &title("Port docs")).await.unwrap();
    set(&b, &pool, USER, &d.id, None, Some(Some("0.15"))).await.unwrap();
    update_with(&b, &pool, USER, &d.id, &Patch { completed: Some(true), ..Patch::default() }).await.unwrap();
    let (view, n) = release(&pool, USER, list, "0.14", Some("2026-12-12")).await.unwrap();
    assert_eq!(n, 1);
    let kept = view.cards.iter().find(|k| k.task.id == d.id).unwrap();
    assert!(!kept.archived && kept.task.milestone.as_deref() == Some(m15.as_str()), "another milestone's card stays in Done");
    let m14 = view.marks.milestones.iter().find(|m| m.name == "0.14").unwrap();
    assert_eq!((m14.state.as_str(), m14.date.as_deref()), (RELEASED, Some("2026-12-12")));
    let done = view.cards.iter().find(|k| k.task.id == a.id).unwrap();
    assert!(done.archived && done.task.milestone.as_deref() == Some(m14.id.as_str()));
    assert!(!view.cards.iter().find(|k| k.task.id == c.id).unwrap().archived, "open cards stay");
    assert_eq!(release(&pool, USER, list, " ", None).await.map(|_| ()), Err(DefError::Field("milestone")));

    // Search by operators.
    let find = |q: &str| {
        let f = store::Filter { status: Some("all".into()), q: Some(q.into()), ..Default::default() };
        let pool = Arc::clone(&pool);
        async move { db::pool::with_user_db(&pool, USER, move |c| store::tasks(c, &f)).await.unwrap().into_iter().map(|t| t.title).collect::<Vec<_>>() }
    };
    assert_eq!(find("milestone:0.14").await, ["Fix login"]);
    assert_eq!(find("milestone:open").await, ["Write docs", "Port docs"]);
    assert_eq!(find("label:defect").await, ["Fix login"]);
    assert_eq!(find("#2").await, ["Write docs"]);
    assert_eq!(find("login #1").await, ["Fix login"]);
    assert!(find("docs #1").await.is_empty());
}

#[tokio::test]
async fn a_list_kept_from_a_board_keeps_labels_as_categories() {
    let (_tmp, pool) = pool();
    let list = db::pool::with_user_db(&pool, USER, store::ensure_default_list).await.unwrap();
    let a = create_with(&none(), &pool, USER, list, &title("A")).await.unwrap();
    let a_id = a.id.clone();
    let (labels, number) = db::pool::with_user_db(&pool, USER, move |c| {
        // As a board's cards come into the list kept from it: labels, no number.
        let stored = with_labels(None, &[LabelInput { id: None, name: "Bug".into(), color: Some("red".into()) }]).unwrap();
        board::save_layout(c, list, &stored)?;
        let bug = Marks::of(&stored).labels[0].id.clone();
        c.execute("UPDATE tasks SET labels = ?2, number = NULL WHERE id = ?1", params![a_id, json!([bug]).to_string()]).map_err(sql)?;
        keep_from_board(c, list)?;
        let t = store::task(c, &a_id)?.unwrap();
        Ok((t.labels, t.number))
    })
    .await
    .unwrap();
    assert_eq!((labels.len(), number), (1, Some(2)), "the label is a category now, and a number given (1 was given before)");
    assert_eq!(categories_of(&pool, &a.id).await, ["Bug"]);
}
