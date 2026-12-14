use std::sync::Arc;
use std::time::Duration;

use super::*;
use crate::db::tag_jobs as store;
use crate::imap::client::mock::MockImapClient;
use crate::imap::client::ImapCredentials;

const USER: &str = "ab12cd";

struct Env {
    _tmp: tempfile::TempDir,
    db: Arc<db::pool::DbPoolManager>,
    mock: Arc<MockImapClient>,
}

impl Env {
    fn new(mock: MockImapClient) -> Self {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().to_str().unwrap().to_string();
        crate::auth::user_data::provision_user_data(&dir, USER).unwrap();
        let db = Arc::new(db::pool::DbPoolManager::new(dir, 2, Duration::from_secs(600), 10));
        Env { _tmp: tmp, db, mock: Arc::new(mock) }
    }

    fn ctx(&self) -> JobCtx {
        JobCtx {
            imap: self.mock.clone(),
            creds: ImapCredentials { host: "imap.example.com".into(), port: 993, tls: true, email: "alice@example.com".into(), password: "x".into() },
            db: self.db.clone(),
            user_hash: USER.into(),
            events: None,
            search: None,
        }
    }

    async fn sql<T: Send + 'static>(&self, f: impl FnOnce(&rusqlite::Connection) -> Result<T, String> + Send + 'static) -> T {
        db::pool::with_user_db(&self.db, USER, f).await.unwrap()
    }

    /// Cache `count` messages (UIDs 1..=count) of `folder` with these flags.
    async fn cache(&self, folder: &str, count: u32, flags: &str) {
        let (folder, flags) = (folder.to_string(), flags.to_string());
        self.sql(move |c| {
            db::folders::insert_folder_if_new(c, &folder, None, "")?;
            for uid in 1..=count {
                db::messages::upsert_message(
                    c,
                    &folder,
                    uid,
                    db::messages::UpsertMessageParams {
                        message_id: None,
                        in_reply_to: None,
                        references_header: None,
                        subject: "Hello",
                        from_address: "bob@example.com",
                        from_name: "Bob",
                        to_json: "[]",
                        cc_json: "[]",
                        date: "",
                        date_epoch: i64::from(uid),
                        flags_csv: &flags,
                        size: 10,
                        has_attachments: false,
                        snippet: "",
                        reaction: None,
                    },
                )?;
            }
            Ok(())
        })
        .await;
    }

    async fn job(&self, kind: &str, plan: BulkPlan) -> String {
        let total = count(&plan.steps);
        let plan = serde_json::to_string(&JobPlan::Bulk(plan)).unwrap();
        let kind = kind.to_string();
        self.sql(move |c| store::insert_job(c, "job-1", &kind, "", &plan, total)).await;
        "job-1".into()
    }

    async fn row(&self) -> store::JobRow {
        self.sql(|c| store::get_job(c, "job-1")).await.unwrap()
    }

    async fn plan(&self) -> BulkPlan {
        match serde_json::from_str::<JobPlan>(&self.row().await.plan).unwrap() {
            JobPlan::Bulk(p) => p,
            other => panic!("not a bulk plan: {other:?}"),
        }
    }
}

fn all(folder: &str, n: u32) -> Vec<(String, u32)> {
    (1..=n).map(|u| (folder.to_string(), u)).collect()
}

#[test]
fn uid_sets_are_compact_and_round_trip() {
    assert_eq!(compress(&[5, 1, 2, 3, 3, 9, 10]), "1:3,5,9:10");
    assert_eq!(expand("1:3,5,9:10"), [1, 2, 3, 5, 9, 10]);
    assert_eq!(compress(&[]), "");
    assert!(expand("").is_empty());
    let many: Vec<u32> = (1..=5000).filter(|u| u % 7 != 0).collect();
    assert_eq!(expand(&compress(&many)), many);
}

#[test]
fn steps_per_folder_skip_the_destination() {
    let mut messages = all("INBOX", 3);
    messages.extend(all("Archive", 2));
    messages.push(("Work".into(), 7));
    let steps = plan_steps(&messages, Some("Archive"));
    let folders: Vec<&str> = steps.iter().map(|s| s.folder.as_str()).collect();
    assert_eq!(folders, ["INBOX", "Work"], "messages already there stay out");
    assert_eq!(steps[0].uids, "1:3");
    assert_eq!(steps[0].to.as_deref(), Some("Archive"));
    assert_eq!(count(&steps), 4);
}

#[tokio::test]
async fn archive_runs_in_batches_and_can_be_undone() {
    let env = Env::new(MockImapClient::new().with_mailbox(&[("INBOX", 1200), ("Archive", 0)]));
    env.cache("INBOX", 1200, "\\Seen").await;
    let plan = BulkPlan { action: BulkAction::Move, steps: plan_steps(&all("INBOX", 1200), Some("Archive")), undo: Vec::new(), undone: false, moved: 0 };
    let id = env.job("bulk:archive", plan).await;
    crate::tag_jobs::run(&env.ctx(), &id).await;

    let row = env.row().await;
    assert_eq!((row.job.state.as_str(), row.job.done, row.job.total, row.job.failed), ("done", 1200, 1200, 0));
    let moves: Vec<usize> = env.mock.moves.lock().unwrap().iter().map(|m| m.1.len()).collect();
    assert_eq!(moves, [BATCH, BATCH, 200]);
    let boxes = env.mock.mailbox();
    assert!(boxes["INBOX"].is_empty());
    assert_eq!(boxes["Archive"].len(), 1200);
    let left = env.sql(|c| db::messages::count_messages(c, "INBOX")).await;
    assert_eq!(left, 0, "moved messages leave the cache");

    // Undo: back with the UIDs the server gave them.
    assert!(row.job.undoable);
    let plan = env.plan().await;
    assert_eq!(plan.undo.len(), 1);
    assert_eq!((plan.undo[0].folder.as_str(), plan.undo[0].to.as_deref()), ("Archive", Some("INBOX")));
    assert_eq!(expand(&plan.undo[0].uids).len(), 1200);
    let back = plan.undo_plan();
    env.sql(|c| store::delete_job(c, "job-1").map(|_| ())).await;
    let id = env.job("bulk:undo", back).await;
    crate::tag_jobs::run(&env.ctx(), &id).await;
    let boxes = env.mock.mailbox();
    assert_eq!((boxes["INBOX"].len(), boxes["Archive"].len()), (1200, 0));
    assert!(!env.row().await.job.undoable, "an undo has no undo of its own");
}

#[tokio::test]
async fn a_lost_connection_stops_and_the_job_resumes_where_it_was() {
    let env = Env::new(MockImapClient::new().with_mailbox(&[("INBOX", 1200), ("Trash", 0)]));
    env.mock.moves_until_failure(Some(1));
    let plan = BulkPlan { action: BulkAction::Move, steps: plan_steps(&all("INBOX", 1200), Some("Trash")), undo: Vec::new(), undone: false, moved: 0 };
    let id = env.job("bulk:trash", plan).await;
    crate::tag_jobs::run(&env.ctx(), &id).await;
    let row = env.row().await;
    assert_eq!((row.job.state.as_str(), row.job.done), ("failed", BATCH as u32));
    assert_eq!(env.plan().await.steps[0].done, BATCH as u32);
    assert!(!row.job.undoable, "not while it can still resume");

    env.mock.moves_until_failure(None);
    env.sql(|c| store::set_state(c, "job-1", store::state::RUNNING, None)).await;
    crate::tag_jobs::run(&env.ctx(), &id).await;
    let row = env.row().await;
    assert_eq!((row.job.state.as_str(), row.job.done, row.job.total), ("done", 1200, 1200), "nothing counted twice");
    assert_eq!(env.mock.mailbox()["Trash"].len(), 1200);
    assert_eq!(expand(&env.plan().await.undo[0].uids).len(), 1200, "undo covers both runs");
}

#[tokio::test]
async fn stop_ends_after_the_current_batch() {
    let env = Env::new(MockImapClient::new().with_mailbox(&[("INBOX", 1200), ("Archive", 0)]));
    let plan = BulkPlan { action: BulkAction::Move, steps: plan_steps(&all("INBOX", 1200), Some("Archive")), undo: Vec::new(), undone: false, moved: 0 };
    let id = env.job("bulk:archive", plan).await;
    env.sql(|c| store::request_cancel(c, "job-1").map(|_| ())).await;
    crate::tag_jobs::run(&env.ctx(), &id).await;
    let row = env.row().await;
    assert_eq!((row.job.state.as_str(), row.job.done), ("cancelled", 0));
    assert_eq!(env.mock.mailbox()["INBOX"].len(), 1200, "nothing moved");
}

#[tokio::test]
async fn flags_change_on_the_server_and_in_the_cache() {
    let env = Env::new(MockImapClient::new());
    env.cache("INBOX", 600, "").await;
    let plan = BulkPlan {
        action: BulkAction::Flag { flag: "\\Seen".into(), add: true },
        steps: plan_steps(&all("INBOX", 600), None),
        undo: Vec::new(),
        undone: false,
        moved: 0,
    };
    let id = env.job("bulk:read", plan).await;
    crate::tag_jobs::run(&env.ctx(), &id).await;
    let row = env.row().await;
    assert_eq!((row.job.state.as_str(), row.job.done), ("done", 600));
    assert!(!row.job.undoable, "marking read has no undo");
    let unread = env
        .sql(|c| db::messages::count_messages_in(c, "INBOX", db::messages::ListFilter { unread: true, ..Default::default() }))
        .await;
    assert_eq!(unread, 0);
}

#[tokio::test]
async fn tags_are_added_and_removed() {
    let env = Env::new(MockImapClient::new().with_mailbox(&[("INBOX", 30)]));
    let kw = env.sql(|c| db::tags::create_tag(c, "tag-work", "Work", "#3b82f6")).await;
    for add in [true, false] {
        let plan = BulkPlan {
            action: BulkAction::Tag { tag_id: "tag-work".into(), add },
            steps: plan_steps(&all("INBOX", 30), None),
            undo: Vec::new(),
            undone: false,
            moved: 0,
        };
        env.sql(|c| store::delete_job(c, "job-1").map(|_| ())).await;
        let id = env.job(if add { "bulk:tag" } else { "bulk:untag" }, plan).await;
        crate::tag_jobs::run(&env.ctx(), &id).await;
        assert_eq!(env.row().await.job.state, "done");
        let tagged = env.mock.mailbox()["INBOX"].values().filter(|f| f.iter().any(|k| k.eq_ignore_ascii_case(&kw))).count();
        assert_eq!(tagged, if add { 30 } else { 0 });
    }
}

#[tokio::test]
async fn delete_expunges_the_trash() {
    let env = Env::new(MockImapClient::new().with_mailbox(&[("Trash", 40), ("INBOX", 5)]));
    env.cache("Trash", 40, "\\Seen").await;
    let plan = BulkPlan { action: BulkAction::Delete, steps: plan_steps(&all("Trash", 40), None), undo: Vec::new(), undone: false, moved: 0 };
    let id = env.job("bulk:delete", plan).await;
    crate::tag_jobs::run(&env.ctx(), &id).await;
    assert_eq!(env.row().await.job.state, "done");
    let boxes = env.mock.mailbox();
    assert!(boxes["Trash"].is_empty());
    assert_eq!(boxes["INBOX"].len(), 5);
    assert_eq!(env.sql(|c| db::messages::count_messages(c, "Trash")).await, 0);
}

#[tokio::test]
async fn a_renumbered_folder_stops_the_job_before_the_next_batch() {
    let env = Env::new(MockImapClient::new().with_mailbox(&[("INBOX", 1200), ("Archive", 0)]));
    env.mock.set_uid_validity("INBOX", 5);
    let mut steps = plan_steps(&all("INBOX", 1200), Some("Archive"));
    steps[0].uid_validity = 5;
    let id = env.job("bulk:archive", BulkPlan::new(BulkAction::Move, steps)).await;
    env.mock.moves_until_failure(Some(1));
    crate::tag_jobs::run(&env.ctx(), &id).await;
    assert_eq!(env.row().await.job.done, BATCH as u32);
    // The server renumbers INBOX meanwhile: resuming touches nothing.
    env.mock.moves_until_failure(None);
    env.mock.set_uid_validity("INBOX", 6);
    env.sql(|c| store::set_state(c, "job-1", store::state::RUNNING, None)).await;
    crate::tag_jobs::run(&env.ctx(), &id).await;
    let row = env.row().await;
    assert_eq!(row.job.state, "failed");
    assert!(row.job.error.as_deref().unwrap_or("").contains("UIDVALIDITY"), "{:?}", row.job.error);
    assert_eq!(env.mock.moves.lock().unwrap().len(), 1, "no batch after the change");
    // The undo knows which UIDVALIDITY its UIDs belong to.
    assert_eq!(env.plan().await.undo[0].uid_validity, 1);
}

#[tokio::test]
async fn an_undo_takes_back_only_what_the_server_reported() {
    // No stateful mailbox: the server reports new UIDs for two of three.
    let env = Env::new(MockImapClient::new().with_copyuid(vec![(1, 101), (2, 102)]));
    env.cache("INBOX", 3, "").await;
    let id = env.job("bulk:archive", BulkPlan::new(BulkAction::Move, plan_steps(&all("INBOX", 3), Some("Archive")))).await;
    crate::tag_jobs::run(&env.ctx(), &id).await;
    let row = env.row().await;
    assert_eq!((row.job.state.as_str(), row.job.done), ("done", 3));
    assert!(row.job.undoable);
    assert_eq!((row.job.undo_count, row.job.moved), (2, 3), "partly undoable");

    // None reported: nothing to undo.
    let env = Env::new(MockImapClient::new());
    env.cache("INBOX", 3, "").await;
    let id = env.job("bulk:archive", BulkPlan::new(BulkAction::Move, plan_steps(&all("INBOX", 3), Some("Archive")))).await;
    crate::tag_jobs::run(&env.ctx(), &id).await;
    let row = env.row().await;
    assert!(!row.job.undoable);
    assert_eq!((row.job.undo_count, row.job.moved), (0, 3));
}

/// A server without MOVE copied a batch but could not remove the originals:
/// the batch is not tried again message by message (that would copy twice).
#[tokio::test]
async fn a_copy_that_could_not_be_removed_is_not_copied_again() {
    let env = Env::new(MockImapClient::new().with_mailbox(&[("INBOX", 3), ("Archive", 0)]));
    env.cache("INBOX", 3, "").await;
    env.mock.copy_then_fail_moves(true);
    let id = env.job("bulk:archive", BulkPlan::new(BulkAction::Move, plan_steps(&all("INBOX", 3), Some("Archive")))).await;
    crate::tag_jobs::run(&env.ctx(), &id).await;
    let row = env.row().await;
    assert_eq!((row.job.state.as_str(), row.job.done, row.job.failed), ("done", 0, 3));
    assert_eq!(env.mock.moves.lock().unwrap().len(), 1, "one try");
    assert_eq!(env.mock.mailbox()["Archive"].len(), 3, "one copy each");
    assert_eq!(env.sql(|c| db::messages::count_messages(c, "INBOX")).await, 3, "still cached where they are");
}

/// Undoing a bulk archive of a muted conversation: the mail moved back into
/// the inbox is not archived again by the next sync.
#[tokio::test]
async fn moving_back_into_the_inbox_is_remembered_for_mute() {
    let env = Env::new(MockImapClient::new().with_mailbox(&[("INBOX", 0), ("Archive", 2)]));
    env.sql(|c| {
        db::folders::insert_folder_if_new(c, "Archive", None, "")?;
        for (uid, mid) in [(1, "<bu-a@example.org>"), (2, "<bu-b@example.org>")] {
            db::messages::upsert_message(c, "Archive", uid, db::messages::UpsertMessageParams {
                message_id: Some(mid), in_reply_to: Some("<bu-root@example.org>"), references_header: None, subject: "Re", from_address: "bob@example.com", from_name: "",
                to_json: "[]", cc_json: "[]", date: "", date_epoch: 1, flags_csv: "\\Seen", size: 1, has_attachments: false, snippet: "", reaction: None,
            })?;
        }
        db::mute::mute(c, "<bu-root@example.org>", "Plans", 1)
    })
    .await;
    let id = env.job("bulk:undo", BulkPlan::new(BulkAction::Move, plan_steps(&all("Archive", 2), Some("INBOX")))).await;
    crate::tag_jobs::run(&env.ctx(), &id).await;
    assert_eq!(env.row().await.job.state, "done");
    assert!(crate::mute::was_moved_in(USER, Some("<bu-a@example.org>")));
    assert!(crate::mute::was_moved_in(USER, Some("<bu-b@example.org>")));
}

/// A filter run over mail already there: flags and tags on every message,
/// then the move, which can be undone as a bulk move can.
#[tokio::test]
async fn a_filter_flags_tags_then_moves() {
    let env = Env::new(MockImapClient::new().with_mailbox(&[("INBOX", 20), ("News", 5)]));
    env.cache("INBOX", 20, "").await;
    env.cache("News", 5, "").await;
    let kw = env.sql(|c| db::tags::create_tag(c, "tag-news", "News", "#3b82f6")).await;
    let mut steps = plan_steps(&all("INBOX", 20), None);
    steps[0].to = Some("News".into());
    // Already in News: only flagged and tagged.
    steps.extend(plan_steps(&all("News", 5), None));
    let action = BulkAction::Filter { flags: vec!["\\Seen".into()], tags: vec!["tag-news".into()] };
    let id = env.job("bulk:filter", BulkPlan::new(action, steps)).await;
    crate::tag_jobs::run(&env.ctx(), &id).await;

    let row = env.row().await;
    assert_eq!((row.job.state.as_str(), row.job.done, row.job.total), ("done", 25, 25));
    let boxes = env.mock.mailbox();
    assert_eq!((boxes["INBOX"].len(), boxes["News"].len()), (0, 25));
    let tagged = boxes["News"].values().filter(|f| f.iter().any(|k| k.eq_ignore_ascii_case(&kw))).count();
    assert_eq!(tagged, 25, "tags went with the moved messages");
    let seen: Vec<(String, usize)> = env.mock.flag_changes.lock().unwrap().iter().filter(|c| c.2 == ["\\Seen"] && c.3).map(|c| (c.0.clone(), c.1.len())).collect();
    assert_eq!(seen, [("INBOX".to_string(), 20), ("News".to_string(), 5)], "marked read before the move");
    assert!(row.job.undoable, "the move can be undone");
    assert_eq!(expand(&env.plan().await.undo[0].uids).len(), 20);
}
