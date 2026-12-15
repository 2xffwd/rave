//! Rave's own lists, the three-way merge, reminders and finding the mail a
//! task came from.

use std::sync::Arc;
use std::time::Duration;

use super::*;
use vtodo::{DueInput, MailLink};

const USER: &str = "fedcba9876543210fedcba9876543210fedcba9876543210fedcba9876543210";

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

#[tokio::test]
async fn local_tasks_are_created_changed_completed_and_deleted() {
    let (_tmp, pool) = pool();
    let list = db::pool::with_user_db(&pool, USER, store::ensure_default_list).await.unwrap();
    let b = none();
    let p = Patch {
        title: Some("Write the report".into()),
        notes: Some("Chapters 1–3".into()),
        due: Some(Some(DueInput { value: "2027-03-01T15:00".into(), all_day: false, zone: Some("Europe/Stockholm".into()) })),
        priority: Some(1),
        reminder_minutes: Some(Some(60)),
        ..Patch::default()
    };
    let t = create_with(&b, &pool, USER, list, &p).await.unwrap();
    assert_eq!((t.title.as_str(), t.due.as_deref(), t.due_zone.as_deref(), t.priority, t.reminder_minutes), ("Write the report", Some("2027-03-01T15:00:00"), Some("Europe/Stockholm"), 1, Some(60)));
    let child = create_with(&b, &pool, USER, list, &Patch { title: Some("Outline".into()), parent_uid: Some(Some(t.uid.clone())), ..Patch::default() }).await.unwrap();
    assert_eq!(child.parent_id.as_deref(), Some(t.id.as_str()));

    let done = update_with(&b, &pool, USER, &t.id, &Patch { completed: Some(true), ..Patch::default() }).await.unwrap();
    assert!(done.completed && done.completed_at.is_some());
    assert_eq!(done.notes, "Chapters 1–3", "untouched fields stay");
    let open = db::pool::with_user_db(&pool, USER, move |c| store::tasks(c, &store::Filter { list_id: Some(list), status: Some("open".into()), ..Default::default() })).await.unwrap();
    assert_eq!(open.iter().map(|t| t.title.as_str()).collect::<Vec<_>>(), ["Outline"]);
    assert_eq!(db::pool::with_user_db(&pool, USER, move |c| store::list(c, list)).await.unwrap().unwrap().open, 1);

    delete_with(&b, &pool, USER, &t.id).await.unwrap();
    let left = db::pool::with_user_db(&pool, USER, |c| store::tasks(c, &store::Filter::default())).await.unwrap();
    assert_eq!(left.len(), 1);
    assert_eq!(left[0].parent_id, None, "an orphan shows at the top");
    // Synced lists without their service (demo mode): refused, nothing kept.
    let caldav = db::pool::with_user_db(&pool, USER, |c| {
        c.execute("INSERT INTO cal_sources (kind, name, url_enc, host, tasks) VALUES ('caldav', 'Server', x'', 'dav.example.com', 1)", []).map_err(store::sql)?;
        let s = c.last_insert_rowid();
        c.execute("INSERT INTO task_lists (kind, source_id, remote_id, name) VALUES ('caldav', ?1, 'https://dav.example.com/t/', 'Remote')", [s]).map_err(store::sql)?;
        Ok(c.last_insert_rowid())
    })
    .await
    .unwrap();
    let r = create_with(&b, &pool, USER, caldav, &Patch { title: Some("x".into()), ..Patch::default() }).await;
    assert_eq!(r.unwrap_err(), TaskError::Unavailable);
    // Usage counts (crate::internal_stats): only what was made and done.
    let stats = pool.stats();
    assert_eq!((stats.pending(USER, crate::internal_stats::Key::TasksCreated), stats.pending(USER, crate::internal_stats::Key::TasksCompleted)), (2, 1));
}

#[tokio::test]
async fn search_finds_words_in_title_or_notes_across_lists() {
    let (_tmp, pool) = pool();
    let a = db::pool::with_user_db(&pool, USER, store::ensure_default_list).await.unwrap();
    let b = db::pool::with_user_db(&pool, USER, |c| store::create_local_list(c, "Home", "green")).await.unwrap().unwrap();
    let be = none();
    let mk = |title: &str, notes: &str| Patch { title: Some(title.into()), notes: Some(notes.into()), ..Patch::default() };
    create_with(&be, &pool, USER, a, &mk("Ring Åsa", "")).await.unwrap();
    let done = create_with(&be, &pool, USER, b, &mk("Pay rent", "ring the bank first")).await.unwrap();
    update_with(&be, &pool, USER, &done.id, &Patch { completed: Some(true), ..Patch::default() }).await.unwrap();
    create_with(&be, &pool, USER, b, &mk("Buy milk", "")).await.unwrap();
    let find = |q: &'static str| {
        let pool = pool.clone();
        async move {
            db::pool::with_user_db(&pool, USER, move |c| store::tasks(c, &store::Filter { q: Some(q.into()), ..Default::default() }))
                .await
                .unwrap()
                .into_iter()
                .map(|t| t.title)
                .collect::<Vec<_>>()
        }
    };
    assert_eq!(find("RING").await, ["Ring Åsa", "Pay rent"], "title or notes, open first");
    assert_eq!(find("åsa").await, ["Ring Åsa"], "beyond ASCII");
    assert_eq!(find("bank ring").await, ["Pay rent"], "every word");
    assert!(find("nothing").await.is_empty());
}

#[tokio::test]
async fn lists_of_raves_own() {
    let (_tmp, pool) = pool();
    let ls = db::pool::with_user_db(&pool, USER, store::lists).await.unwrap();
    assert_eq!(ls.iter().map(|l| (l.name.as_str(), l.kind.as_str())).collect::<Vec<_>>(), [("Tasks", "local")], "a default list");
    let id = db::pool::with_user_db(&pool, USER, |c| store::create_local_list(c, "Home", "green")).await.unwrap().unwrap();
    db::pool::with_user_db(&pool, USER, move |c| store::update_list(c, id, Some("House"), Some("teal"), None)).await.unwrap();
    let l = db::pool::with_user_db(&pool, USER, move |c| store::list(c, id)).await.unwrap().unwrap();
    assert_eq!((l.name.as_str(), l.color.as_str()), ("House", "teal"));
    assert!(store::check_color("chartreuse").is_err());
    assert_eq!(store::clean_list_name(" \u{7}  "), None);
    assert!(db::pool::with_user_db(&pool, USER, move |c| store::delete_local_list(c, id)).await.unwrap());
}

#[test]
fn three_way_takes_the_users_fields_unless_both_changed_one() {
    let base = Todo { uid: "u".into(), title: "A".into(), notes: "n".into(), priority: 5, ..Todo::default() };
    let theirs_notes = Todo { notes: "theirs".into(), ..base.clone() };
    let mine = Patch { title: Some("B".into()), ..Patch::default() };
    assert_eq!(three_way(&base, &theirs_notes, &mine), Some(mine.clone()), "different fields");
    let theirs_title = Todo { title: "C".into(), ..base.clone() };
    assert_eq!(three_way(&base, &theirs_title, &mine), None, "the same field");
    let same = Todo { title: "B".into(), ..base.clone() };
    assert_eq!(three_way(&base, &same, &mine), Some(mine.clone()), "the same change on both sides");
    let theirs_done = Todo { completed: true, ..base.clone() };
    assert_eq!(three_way(&base, &theirs_done, &Patch { completed: Some(false), ..Patch::default() }), None);
    let theirs_due = Todo { due: Some(vtodo::Due { value: "2027-01-01".into(), all_day: true, zone: None }), ..base.clone() };
    assert_eq!(three_way(&base, &theirs_due, &Patch { due: Some(None), ..Patch::default() }), None);
    assert!(three_way(&base, &theirs_due, &Patch { priority: Some(1), ..Patch::default() }).is_some());
    // A board move (status and column) against a status or column changed elsewhere.
    let move_to = |status: &str, column: Option<&str>| Patch { status: Some(status.into()), column: Some(column.map(str::to_string)), ..Patch::default() };
    let theirs_doing = Todo { status: Some("IN-PROCESS".into()), ..base.clone() };
    assert_eq!(three_way(&base, &theirs_doing, &move_to("NEEDS-ACTION", Some("review"))), None, "both moved it");
    assert!(three_way(&base, &theirs_doing, &move_to("IN-PROCESS", None)).is_some(), "the same move");
    assert!(three_way(&base, &theirs_notes, &move_to("COMPLETED", None)).is_some(), "a move and a text change");
    let theirs_column = Todo { column: Some("qa".into()), ..base.clone() };
    assert_eq!(three_way(&base, &theirs_column, &move_to("NEEDS-ACTION", Some("review"))), None);
}

#[tokio::test]
async fn reminders_of_open_tasks_are_due_and_open_the_task() {
    let (_tmp, pool) = pool();
    let list = db::pool::with_user_db(&pool, USER, store::ensure_default_list).await.unwrap();
    let b = none();
    let due = |v: &str| Some(Some(DueInput { value: v.into(), all_day: false, zone: Some("Europe/Stockholm".into()) }));
    let t = create_with(&b, &pool, USER, list, &Patch { title: Some("Call the bank".into()), due: due("2027-03-01T10:00"), reminder_minutes: Some(Some(15)), ..Patch::default() }).await.unwrap();
    let done = create_with(&b, &pool, USER, list, &Patch { title: Some("Done already".into()), due: due("2027-03-01T10:00"), reminder_minutes: Some(Some(15)), completed: Some(true), ..Patch::default() }).await.unwrap();
    assert!(done.completed);
    // 10:00 Stockholm = 09:00Z; 15 min before = 08:45Z.
    let at = |s: &str| chrono::DateTime::parse_from_rfc3339(s).unwrap().timestamp();
    let found = db::pool::with_user_db(&pool, USER, move |c| crate::calendar::reminders::due_reminders(c, at("2027-03-01T08:44:00Z"), at("2027-03-01T08:45:00Z"))).await.unwrap();
    assert_eq!(found.len(), 1, "{found:?}");
    let r = &found[0];
    assert_eq!((r.title.as_str(), r.start.as_str(), r.minutes_before), ("Call the bank", "2027-03-01T09:00:00Z", 15));
    assert_eq!(r.id, format!("task:{list}:{}", t.id));
    assert!(db::pool::with_user_db(&pool, USER, move |c| crate::calendar::reminders::due_reminders(c, at("2027-03-01T08:45:00Z"), at("2027-03-01T08:46:00Z"))).await.unwrap().is_empty());
}

#[tokio::test]
async fn the_mail_is_found_where_it_is_now() {
    let (_tmp, pool) = pool();
    let list = db::pool::with_user_db(&pool, USER, store::ensure_default_list).await.unwrap();
    let p = Patch {
        title: Some("Reply to the offer".into()),
        mail: Some(Some(MailLink { message_id: Some("<offer@example.com>".into()), folder: Some("INBOX".into()), uid: Some(5) })),
        ..Patch::default()
    };
    let t = create_with(&none(), &pool, USER, list, &p).await.unwrap();
    let find = |t: store::TaskView| {
        let pool = Arc::clone(&pool);
        async move { db::pool::with_user_db(&pool, USER, move |c| find_mail(c, &t)).await.unwrap() }
    };
    assert_eq!(find(t.clone()).await, None, "not in the cache");
    let msg = |folder: &'static str, uid: u32, id: &'static str| {
        let pool = Arc::clone(&pool);
        async move {
            db::pool::with_user_db(&pool, USER, move |c| {
                let p = crate::db::messages::UpsertMessageParams {
                    message_id: Some(id),
                    in_reply_to: None,
                    references_header: None,
                    subject: "Offer",
                    from_address: "seller@example.com",
                    from_name: "Seller",
                    to_json: "[]",
                    cc_json: "[]",
                    date: "2027-01-01",
                    date_epoch: 0,
                    flags_csv: "",
                    size: 0,
                    has_attachments: false,
                    snippet: "",
                    reaction: None,
                };
                let f = crate::db::folders::UpsertFolderParams {
                    name: folder,
                    delimiter: None,
                    parent: None,
                    flags_csv: "",
                    is_subscribed: true,
                    total_count: 0,
                    unread_count: 0,
                    uid_validity: 0,
                    highest_modseq: 0,
                };
                crate::db::folders::upsert_folder(c, f).map_err(|e| e.to_string())?;
                crate::db::messages::upsert_message(c, folder, uid, p).map(|_| ())
            })
            .await
            .unwrap()
        }
    };
    // Another mail took UID 5's place; the task's mail moved to Archive.
    msg("INBOX", 5, "<other@example.com>").await;
    msg("Archive", 9, "<offer@example.com>").await;
    assert_eq!(find(t.clone()).await, Some(("Archive".to_string(), 9)));
}
