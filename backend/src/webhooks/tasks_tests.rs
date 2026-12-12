//! Task events: which event a hook gets, the storm rules, the payloads and
//! a batch from the task store to the queue.

use std::sync::Arc;
use std::time::Duration;

use super::*;
use crate::calendar::http::PrivateHosts;
use crate::tasks::hooks::{ColumnRef, Snap};
use crate::webhooks::{EVENT_TASK_MANY, HookOptions, MAX_PER_USER, WebhookHttp, new_hook_id};

const USER: &str = "5e7a9c1b3d5f7092a4c6e8f0b2d4f6a85e7a9c1b3d5f7092a4c6e8f0b2d4f6a8";

fn snap(title: &str) -> Snap {
    Snap {
        list_id: 3,
        title: title.into(),
        notes: "Private notes".into(),
        due: Some("2027-01-12".into()),
        due_all_day: true,
        priority: 0,
        completed: false,
        status: None,
        column_id: None,
        order_key: String::new(),
        archived: false,
        assignees: vec!["@bo:example.com".into()],
        labels: vec![],
        milestone: None,
        links: vec![],
    }
}

fn change(kind: Kind, n: i64) -> TaskChange {
    TaskChange {
        task_id: format!("task-{n}"),
        kind,
        by: Some("@bo:example.com".into()),
        list: ListRef { id: 3, name: "Garden".into(), kind: "matrix".into(), room: Some("!garden:example.com".into()) },
        task: snap("Plant bulbs"),
        column: Some(ColumnRef { id: "doing".into(), name: "In progress".into(), role: Some("in_progress".into()) }),
        changes: if kind == Kind::Updated { vec!["title", "notes", "column"] } else { vec![] },
        previous: (kind == Kind::Updated).then(|| snap("Plant")),
        previous_column: (kind == Kind::Updated).then(|| ColumnRef { id: "todo".into(), name: "To do".into(), role: Some("todo".into()) }),
        at: 1_800_000_000 + n,
    }
}

#[test]
fn completion_goes_to_whichever_event_the_hook_takes() {
    let done = change(Kind::Completed, 1);
    assert_eq!(event_for("task.completed task.updated", &done), Some("task.completed"));
    assert_eq!(event_for("task.updated", &done), Some("task.updated"));
    assert_eq!(event_for("task.created", &done), None);
    assert_eq!(event_for("message.received", &change(Kind::Created, 1)), None);
    assert_eq!(event_for("task.deleted", &change(Kind::Deleted, 1)), Some("task.deleted"));
}

#[test]
fn storms_become_summaries() {
    let many: Vec<TaskChange> = (0..(TASK_BURST as i64 + 5)).map(|n| change(Kind::Created, n)).collect();
    let mut w = Window { start: 1000, ..Window::default() };

    // A small batch: one event each.
    let out = plan(&mut w, 1000, many.iter().take(3).map(|c| ("task.created", c)).collect());
    assert_eq!(out.len(), 3);
    assert!(matches!(out[0], Out::One("task.created", _)));

    // A big one (e.g. a whole list moved): one summary.
    let out = plan(&mut w, 1001, many.iter().map(|c| ("task.created", c)).collect());
    let [Out::Many(s, "burst")] = out.as_slice() else { panic!("{out:?}") };
    assert_eq!((s.count, s.events["task.created"], s.lists[&3].1), (TASK_BURST as u32 + 5, TASK_BURST as u32 + 5, TASK_BURST as u32 + 5));
    assert_eq!(w.sent, 4);

    // The minute's cap: the rest is held…
    let mut sent = 0;
    for _ in 0..100 {
        sent += plan(&mut w, 1030, vec![("task.created", &many[0])]).len();
    }
    assert_eq!(sent as u32, TASK_PER_MINUTE - 4);
    assert_eq!(w.held.count, 100 - (TASK_PER_MINUTE - 4));
    // …and sent as one summary once the minute is over, before what comes next.
    let out = plan(&mut w, 1060, vec![("task.updated", &many[1])]);
    assert!(matches!(&out[0], Out::Many(s, "rate") if s.count == 100 - (TASK_PER_MINUTE - 4)), "{out:?}");
    assert!(matches!(out[1], Out::One("task.updated", _)));
    assert_eq!((w.start, w.sent, w.held.count), (1060, 2, 0));
}

#[test]
fn payloads_keep_notes_out_unless_asked() {
    let c = change(Kind::Updated, 7);
    let plain = HookOptions::default();
    let v = task_payload("ev1", 1_800_000_100, "anna@example.com", "wh_1", "task.updated", &c, &plain);
    assert_eq!(v["event"], "task.updated");
    assert_eq!(v["by"], "@bo:example.com");
    assert_eq!(v["list"], json!({"id": 3, "name": "Garden", "kind": "matrix", "room": "!garden:example.com"}));
    assert_eq!(v["task"]["column"]["name"], "In progress");
    assert_eq!(v["task"]["assignees"], json!(["@bo:example.com"]));
    assert_eq!(v["task"]["path"], "#/tasks/3/task-7");
    assert_eq!(v["task"]["url"], Value::Null, "no address known");
    assert_eq!(v["changes"], json!(["title", "notes", "column"]));
    assert_eq!(v["previous"], json!({"title": "Plant", "column": {"id": "todo", "name": "To do", "role": "todo"}}));
    assert!(!v.to_string().contains("Private notes"), "{v}");

    let notes = HookOptions { task_notes: true, app_url: Some("https://mail.example.com/".into()), ..HookOptions::default() };
    let v = task_payload("ev1", 1_800_000_100, "anna@example.com", "wh_1", "task.updated", &c, &notes);
    assert_eq!(v["task"]["notes"], "Private notes");
    assert_eq!(v["previous"]["notes"], "Private notes");
    assert_eq!(v["task"]["url"], "https://mail.example.com/#/tasks/3/task-7");

    // Links by the other card's number, the previous ones when they changed.
    let mut linked = change(Kind::Updated, 9);
    linked.task.links = vec![crate::tasks::links::Stored { kind: "blocked_by".into(), card: Some(12), uid: None }];
    linked.changes = vec!["links"];
    let v = task_payload("ev4", 1_800_000_100, "anna@example.com", "wh_1", "task.updated", &linked, &plain);
    assert_eq!((v["task"]["links"].clone(), v["previous"].clone()), (json!([{"type": "blocked_by", "card": 12}]), json!({"links": []})));

    // A deleted task links to its list.
    let v = task_payload("ev2", 1_800_000_100, "anna@example.com", "wh_1", "task.deleted", &change(Kind::Deleted, 8), &notes);
    assert_eq!((v["task"]["path"].as_str(), v["previous"].is_null()), (Some("#/tasks/3"), true));

    let mut s = Summary::default();
    s.add("task.created", &change(Kind::Created, 1));
    s.add("task.deleted", &change(Kind::Deleted, 2));
    let v = summary_payload("ev3", 1_800_000_100, "anna@example.com", "wh_1", &s, "burst", &notes);
    assert_eq!(v["event"], EVENT_TASK_MANY);
    assert_eq!(v["count"], 2);
    assert_eq!(v["events"], json!({"task.created": 1, "task.deleted": 1}));
    assert_eq!(v["lists"][0]["url"], "https://mail.example.com/#/tasks/3");
    assert!(!v.to_string().contains("Plant bulbs"), "a summary names no task");
}

#[test]
fn options_check_the_address_and_notes_widen() {
    assert_eq!(super::super::clean_app_url("https://mail.example.com"), Some("https://mail.example.com/".into()));
    assert_eq!(super::super::clean_app_url("https://mail.example.com/rave/?x=1#/mail"), Some("https://mail.example.com/rave/".into()));
    assert_eq!(super::super::clean_app_url("javascript:alert(1)"), None);
    assert_eq!(super::super::clean_app_url("https://user:pw@mail.example.com/"), None);
    let bad = HookOptions { app_url: Some("ftp://mail.example.com/".into()), ..HookOptions::default() };
    assert!(bad.normalized().is_err());
    let empty = HookOptions { app_url: Some("  ".into()), ..HookOptions::default() }.normalized().unwrap();
    assert_eq!(empty.app_url, None);
    let off = HookOptions::default();
    let on = HookOptions { task_notes: true, ..HookOptions::default() };
    assert!(off.widened_by(&on));
    assert!(!on.widened_by(&off));
    assert!(!HookOptions::parse(r#"{"chat_filter":"all"}"#).task_notes, "hooks made before task events");
}

// --- From the task store to the queue ---------------------------------------

fn service(dir: &str) -> Arc<Webhooks> {
    let pool = Arc::new(db::pool::DbPoolManager::new(dir.to_string(), 2, Duration::from_secs(600), 10));
    let server_db = Arc::new(db::server::ServerDb::open(dir).unwrap());
    let http = WebhookHttp::new(PrivateHosts::parse_for("127.0.0.1/32", "WEBHOOK_ALLOWED_PRIVATE_HOSTS").unwrap()).unwrap();
    Arc::new(Webhooks::new(http, &[9u8; 32], pool, server_db))
}

async fn add_hook(svc: &Webhooks, events: &str, options: &str) -> String {
    let id = new_hook_id();
    let h = db::webhooks::Hook {
        id: id.clone(),
        name: "Home Assistant".into(),
        url_sealed: svc.seal_url(USER, &id, "http://127.0.0.1:9/hook"),
        url_display: "http://127.0.0.1".into(),
        secret_sealed: svc.seal_secret(USER, &id, "whsec_t"),
        prev_secret_sealed: None,
        prev_secret_until: None,
        scopes: "tasks.read".into(),
        events: events.into(),
        options: options.into(),
        token_id: None,
        enabled: true,
        disabled_reason: None,
        fail_streak: 0,
        first_fail_at: None,
        last_success_at: None,
        last_error: None,
        last_attempt_at: None,
        created_at: now(),
        updated_at: now(),
    };
    db::pool::with_user_db(&svc.pool, USER, move |c| db::webhooks::insert(c, &h, MAX_PER_USER)).await.unwrap();
    id
}

async fn bodies(svc: &Webhooks, hook: &str) -> Vec<Value> {
    let hook = hook.to_string();
    db::pool::with_user_db(&svc.pool, USER, move |c| {
        let mut st = c.prepare("SELECT body FROM webhook_events WHERE hook_id = ?1 ORDER BY id").unwrap();
        let rows = st.query_map([hook], |r| r.get::<_, Vec<u8>>(0)).unwrap();
        Ok(rows.map(|b| serde_json::from_slice(&b.unwrap()).unwrap()).collect())
    })
    .await
    .unwrap()
}

#[tokio::test]
async fn a_batch_of_task_changes_is_queued_per_hook() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().to_str().unwrap().to_string();
    crate::auth::user_data::provision_user_data(&dir, USER).unwrap();
    let svc = service(&dir);
    let all = add_hook(&svc, "task.created task.updated task.completed task.deleted", r#"{"app_url":"https://mail.example.com/"}"#).await;
    let made = add_hook(&svc, "task.created message.received", "{}").await;
    let b = crate::tasks::Backends { caldav: None, google: None };
    let list = db::pool::with_user_db(&svc.pool, USER, crate::tasks::store::ensure_default_list).await.unwrap();
    let t = crate::tasks::create_with(&b, &svc.pool, USER, list, &crate::tasks::vtodo::Patch { title: Some("Change the filter".into()), notes: Some("Model F-7".into()), ..Default::default() })
        .await
        .unwrap();
    crate::tasks::update_with(&b, &svc.pool, USER, &t.id, &crate::tasks::vtodo::Patch { completed: Some(true), ..Default::default() }).await.unwrap();
    // Made and finished in one batch: one task.created, finished already.
    svc.task_touched_by(USER);
    svc.drain_tasks(true).await;
    let got = bodies(&svc, &all).await;
    assert_eq!(got.len(), 1, "{got:?}");
    assert_eq!(got[0]["event"], "task.created");
    assert_eq!(got[0]["task"]["completed"], true);
    assert_eq!(got[0]["task"]["url"], format!("https://mail.example.com/#/tasks/{list}/{}", t.id));
    assert!(got[0]["task"].get("notes").is_none());
    assert_eq!(bodies(&svc, &made).await.len(), 1);

    crate::tasks::delete_with(&b, &svc.pool, USER, &t.id).await.unwrap();
    svc.task_touched_by(USER);
    svc.drain_tasks(true).await;
    let got = bodies(&svc, &all).await;
    assert_eq!(got.len(), 2);
    assert_eq!((got[1]["event"].as_str(), got[1]["by"].as_str()), (Some("task.deleted"), Some("me")));
    assert_eq!(bodies(&svc, &made).await.len(), 1, "a hook without task.deleted gets nothing");
    let head = db::pool::with_user_db(&svc.pool, USER, |c| db::webhooks::heads(c, now())).await.unwrap();
    assert!(head.iter().any(|h| h.event_type == "task.created"), "queued like any event");
}

#[tokio::test]
async fn task_changes_stay_when_their_events_cannot_be_queued() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().to_str().unwrap().to_string();
    crate::auth::user_data::provision_user_data(&dir, USER).unwrap();
    let svc = service(&dir);
    let hook = add_hook(&svc, "task.created task.updated", "{}").await;
    let b = crate::tasks::Backends { caldav: None, google: None };
    let list = db::pool::with_user_db(&svc.pool, USER, crate::tasks::store::ensure_default_list).await.unwrap();
    crate::tasks::create_with(&b, &svc.pool, USER, list, &crate::tasks::vtodo::Patch { title: Some("Water the plants".into()), ..Default::default() }).await.unwrap();
    // The queue refuses (as a full disk or a busy database would).
    db::pool::with_user_db(&svc.pool, USER, |c| {
        c.execute_batch("CREATE TRIGGER refuse BEFORE INSERT ON webhook_events BEGIN SELECT RAISE(ABORT, 'refused'); END;").map_err(|e| e.to_string())
    })
    .await
    .unwrap();
    svc.task_touched_by(USER);
    svc.drain_tasks(true).await;
    assert!(bodies(&svc, &hook).await.is_empty());
    let noted = db::pool::with_user_db(&svc.pool, USER, |c| Ok(crate::tasks::hooks::has_changes(c))).await.unwrap();
    assert!(noted, "the change is still there to take");
    assert!(svc.task_windows.lock().unwrap().is_empty(), "the hook's window did not move on");
    // Once the queue takes events again, the change goes out.
    db::pool::with_user_db(&svc.pool, USER, |c| c.execute_batch("DROP TRIGGER refuse;").map_err(|e| e.to_string())).await.unwrap();
    svc.task_touched_by(USER);
    svc.drain_tasks(true).await;
    let got = bodies(&svc, &hook).await;
    assert_eq!(got.len(), 1, "{got:?}");
    assert_eq!(got[0]["event"], "task.created");
    assert_eq!(svc.task_windows.lock().unwrap().len(), 1);
}
