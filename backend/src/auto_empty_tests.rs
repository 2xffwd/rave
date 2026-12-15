//! Empty Trash and Junk automatically, against the mock IMAP client's
//! stateful mailbox and a real user database.

use std::sync::Arc;

use chrono::{DateTime, Duration, NaiveDate, Utc};

use super::*;
use crate::db::fetch_accounts as fa;
use crate::db::folders::UpsertFolderParams;
use crate::db::messages::UpsertMessageParams;
use crate::imap::client::mock::MockImapClient;
use crate::imap::client::ImapError;

const USER: &str = "u1";

struct Env {
    _tmp: tempfile::TempDir,
    dbm: Arc<db::pool::DbPoolManager>,
    imap: MockImapClient,
    creds: ImapCredentials,
    bus: EventBus,
}

/// A mailbox with these folders (name, special-use flags), all empty.
fn env(folders: &[(&'static str, &'static str)]) -> Env {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().to_str().unwrap().to_string();
    crate::auth::user_data::provision_user_data(&dir, USER).unwrap();
    let dbm = Arc::new(db::pool::DbPoolManager::new(dir, 2, std::time::Duration::from_secs(60), 10));
    let imap = MockImapClient::new().with_mailbox(&folders.iter().map(|(n, _)| (*n, 0)).collect::<Vec<_>>());
    let e = Env {
        _tmp: tmp,
        dbm,
        imap,
        creds: ImapCredentials { host: "mail.example.com".into(), port: 993, tls: true, email: "alice@example.com".into(), password: "pw".into() },
        bus: EventBus::new(),
    };
    let list: Vec<(String, String)> = folders.iter().map(|(n, f)| (n.to_string(), f.to_string())).collect();
    with_db(&e, move |c| {
        for (name, flags) in &list {
            db::folders::upsert_folder(c, UpsertFolderParams { name, delimiter: Some("/"), parent: None, flags_csv: flags, is_subscribed: true, total_count: 0, unread_count: 0, uid_validity: 1, highest_modseq: 0 })?;
        }
        Ok(())
    });
    e
}

fn with_db<T: Send + 'static>(e: &Env, f: impl FnOnce(&rusqlite::Connection) -> Result<T, String> + Send + 'static) -> T {
    let dbm = e.dbm.clone();
    tokio::task::block_in_place(|| tokio::runtime::Handle::current().block_on(db::pool::with_user_db(&dbm, USER, f))).unwrap()
}

fn now() -> DateTime<Utc> {
    // Midday, so "N days ago" is the same day in every time zone test runs in.
    "2026-06-15T12:00:00Z".parse().unwrap()
}

fn days_ago(n: i64) -> NaiveDate {
    (now() - Duration::days(n)).date_naive()
}

/// A message in `folder` on the server and in the cache, received `age`
/// days ago and (where the server keeps it) put in the folder `saved` days ago.
fn put(e: &Env, folder: &'static str, uid: u32, age: i64, saved: Option<i64>, message_id: &'static str) {
    e.imap.put_dated(folder, uid, &["\\Seen"], days_ago(age), saved.map(days_ago));
    let date_epoch = (now() - Duration::days(age)).timestamp();
    with_db(e, move |c| {
        db::messages::upsert_message(c, folder, uid, UpsertMessageParams { message_id: Some(message_id), in_reply_to: None, references_header: None, subject: "s", from_address: "bob@example.com", from_name: "Bob", to_json: "[]", cc_json: "[]", date: "", date_epoch, flags_csv: "\\Seen", size: 10, has_attachments: false, snippet: "", reaction: None })
    });
}

fn settings(e: &Env, trash: Option<u32>, junk: Option<u32>) -> Settings {
    with_db(e, move |c| db::auto_empty::set(c, trash, junk))
}

fn ctx(e: &Env) -> Ctx<'_> {
    Ctx { user_hash: USER, creds: &e.creds, imap_client: &e.imap, db_pool_manager: &e.dbm, event_bus: Some(&e.bus) }
}

async fn run_now(e: &Env, s: &Settings) -> Vec<FolderRun> {
    run(&ctx(e), s, now()).await
}

fn server_uids(e: &Env, folder: &str) -> Vec<u32> {
    e.imap.mailbox().get(folder).map(|m| m.keys().copied().collect()).unwrap_or_default()
}

fn cached_uids(e: &Env, folder: &'static str) -> Vec<u32> {
    with_db(e, move |c| Ok(db::messages::get_all_uids_and_flags(c, folder)?.into_iter().map(|(u, _)| u).collect()))
}

const STANDARD: &[(&str, &str)] = &[("INBOX", ""), ("Trash", "\\Trash"), ("Junk", "\\Junk"), ("Archive", "\\Archive")];

fn list(folders: &[(&str, &str)]) -> Vec<(String, String)> {
    folders.iter().map(|(n, f)| (n.to_string(), f.to_string())).collect()
}

#[test]
fn folders_by_their_mark_else_by_their_whole_name() {
    assert_eq!(resolve(&list(STANDARD), Kind::Trash), Resolved::Found("Trash".into()));
    assert_eq!(resolve(&list(STANDARD), Kind::Junk), Resolved::Found("Junk".into()));
    // Marked under another name (localised Gmail).
    let gmail = list(&[("INBOX", ""), ("[Gmail]/Papperskorgen", "\\Trash"), ("[Gmail]/Skräppost", "\\Junk"), ("Trash", "")]);
    assert_eq!(resolve(&gmail, Kind::Trash), Resolved::Found("[Gmail]/Papperskorgen".into()));
    assert_eq!(resolve(&gmail, Kind::Junk), Resolved::Found("[Gmail]/Skräppost".into()));
    // No marks: the whole name, not a leaf name.
    let plain = list(&[("INBOX", ""), ("Deleted Messages", ""), ("Work/Junk", "")]);
    assert_eq!(resolve(&plain, Kind::Trash), Resolved::Found("Deleted Messages".into()));
    assert_eq!(resolve(&plain, Kind::Junk), Resolved::Missing);
}

#[test]
fn two_candidates_are_ambiguous_and_the_inbox_is_never_one() {
    let two = list(&[("INBOX", ""), ("Trash", "\\Trash"), ("Old Trash", "\\Trash"), ("Spam", ""), ("Junk", "")]);
    assert_eq!(resolve(&two, Kind::Trash), Resolved::Ambiguous);
    assert_eq!(resolve(&two, Kind::Junk), Resolved::Ambiguous);
    let odd = list(&[("INBOX", "\\Junk,\\Trash")]);
    assert_eq!(resolve(&odd, Kind::Trash), Resolved::Missing);
    assert_eq!(resolve(&odd, Kind::Junk), Resolved::Missing);
}

#[test]
fn the_cutoff_is_n_days_back() {
    assert_eq!(cutoff(now(), 7), NaiveDate::from_ymd_opt(2026, 6, 8).unwrap());
    assert_eq!(cutoff(now(), 90), NaiveDate::from_ymd_opt(2026, 3, 17).unwrap());
}

#[tokio::test(flavor = "multi_thread")]
async fn both_off_removes_nothing_and_never_looks() {
    let e = env(STANDARD);
    put(&e, "Trash", 1, 400, None, "<t@example.com>");
    put(&e, "Junk", 1, 400, None, "<j@example.com>");
    settings(&e, None, None);
    assert_eq!(run_due(ctx(&e)).await, 0);
    assert!(e.imap.expire_calls.lock().unwrap().is_empty());
    assert_eq!((server_uids(&e, "Trash"), server_uids(&e, "Junk")), (vec![1], vec![1]));
}

#[tokio::test(flavor = "multi_thread")]
async fn each_folder_has_its_own_period() {
    let e = env(STANDARD);
    put(&e, "Trash", 1, 10, None, "<t@example.com>");
    put(&e, "Junk", 1, 10, None, "<j@example.com>");
    put(&e, "INBOX", 1, 400, None, "<i@example.com>");
    let s = settings(&e, Some(7), Some(30));
    let mut rx = e.bus.subscribe(USER).await;
    let runs = run_now(&e, &s).await;
    assert_eq!(runs.len(), 2);
    assert_eq!((runs[0].kind.as_str(), runs[0].status.as_str(), runs[0].removed, runs[0].by.as_deref()), ("trash", "ok", 1, Some("date")));
    assert_eq!((runs[1].kind.as_str(), runs[1].status.as_str(), runs[1].removed), ("junk", "ok", 0));
    assert!(server_uids(&e, "Trash").is_empty());
    assert!(cached_uids(&e, "Trash").is_empty(), "the cache follows");
    assert_eq!(server_uids(&e, "Junk"), vec![1]);
    assert_eq!(cached_uids(&e, "Junk"), vec![1]);
    assert_eq!(server_uids(&e, "INBOX"), vec![1]);
    assert!(matches!(rx.try_recv(), Ok(MailEvent::FolderUpdated { folder: Some(f) }) if f == "Trash"));
    // Usage counts: the message and its size from the cache (crate::internal_stats).
    let stats = e.dbm.stats();
    assert_eq!((stats.pending(USER, crate::internal_stats::Key::AutoEmptied), stats.pending(USER, crate::internal_stats::Key::AutoEmptiedBytes)), (1, 10));
    let stored = with_db(&e, db::auto_empty::get);
    assert_eq!(stored.last_run_at, Some(now().timestamp()));
    assert_eq!(stored.last_result, runs);
}

#[tokio::test(flavor = "multi_thread")]
async fn before_on_and_after_the_cutoff() {
    let e = env(STANDARD);
    for (uid, age) in [(1, 8), (2, 7), (3, 6)] {
        put(&e, "Trash", uid, age, None, "<t@example.com>");
    }
    let s = settings(&e, Some(7), None);
    let runs = run_now(&e, &s).await;
    assert_eq!(runs[0].removed, 1);
    assert_eq!(server_uids(&e, "Trash"), vec![2, 3], "exactly 7 days old stays one more day");
}

#[tokio::test(flavor = "multi_thread")]
async fn with_save_dates_an_old_message_moved_today_stays() {
    let e = env(STANDARD);
    e.imap.set_savedate(true);
    put(&e, "Trash", 1, 400, Some(0), "<moved-today@example.com>");
    put(&e, "Trash", 2, 400, Some(20), "<trashed-long-ago@example.com>");
    let s = settings(&e, Some(7), None);
    let runs = run_now(&e, &s).await;
    assert_eq!((runs[0].removed, runs[0].by.as_deref()), (1, Some("saved")));
    assert_eq!(server_uids(&e, "Trash"), vec![1]);
}

#[tokio::test(flavor = "multi_thread")]
async fn without_save_dates_the_received_date_counts() {
    let e = env(STANDARD);
    put(&e, "Trash", 1, 400, Some(0), "<moved-today@example.com>");
    put(&e, "Trash", 2, 3, None, "<new@example.com>");
    let s = settings(&e, Some(7), None);
    let runs = run_now(&e, &s).await;
    assert_eq!((runs[0].removed, runs[0].by.as_deref()), (1, Some("date")));
    assert_eq!(server_uids(&e, "Trash"), vec![2]);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_missing_junk_folder_never_means_the_inbox() {
    let e = env(&[("INBOX", ""), ("Trash", "\\Trash")]);
    put(&e, "INBOX", 1, 400, None, "<i@example.com>");
    let s = settings(&e, None, Some(7));
    let runs = run_now(&e, &s).await;
    assert_eq!((runs[0].kind.as_str(), runs[0].status.as_str(), runs[0].folder.as_deref()), ("junk", "missing", None));
    assert!(e.imap.expire_calls.lock().unwrap().is_empty(), "no folder was even searched");
    assert_eq!(server_uids(&e, "INBOX"), vec![1]);
    // Ambiguous: skipped too.
    let e = env(&[("INBOX", ""), ("Junk", ""), ("Spam", "")]);
    put(&e, "Junk", 1, 400, None, "<j@example.com>");
    let runs = run_now(&e, &settings(&e, None, Some(7))).await;
    assert_eq!(runs[0].status, "ambiguous");
    assert_eq!(server_uids(&e, "Junk"), vec![1]);
}

#[tokio::test(flavor = "multi_thread")]
async fn without_uidplus_other_deleted_mail_is_never_expunged() {
    let e = env(STANDARD);
    e.imap.set_uidplus(false);
    put(&e, "Trash", 1, 400, None, "<old@example.com>");
    e.imap.put_dated("Trash", 2, &["\\Deleted"], days_ago(1), None);
    let s = settings(&e, Some(7), None);
    let runs = run_now(&e, &s).await;
    assert_eq!((runs[0].status.as_str(), runs[0].removed), ("unsafe", 0));
    assert_eq!(server_uids(&e, "Trash"), vec![1, 2]);
    assert_eq!(cached_uids(&e, "Trash"), vec![1]);
    // Retried sooner, as a failure.
    assert!(!with_db(&e, |c| Ok(db::auto_empty::is_due(c, now().timestamp() + 60))));
    // Nothing else marked: the old one goes.
    let e = env(STANDARD);
    e.imap.set_uidplus(false);
    put(&e, "Trash", 1, 400, None, "<old@example.com>");
    let runs = run_now(&e, &settings(&e, Some(7), None)).await;
    assert_eq!((runs[0].status.as_str(), runs[0].removed), ("ok", 1));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_failed_folder_is_noted_and_retried_within_the_hour() {
    let e = env(STANDARD);
    put(&e, "Trash", 1, 400, None, "<old@example.com>");
    let s = settings(&e, Some(7), Some(7));
    e.imap.fail_with(Some(ImapError::ProtocolError("Server busy".into())));
    let runs = run_now(&e, &s).await;
    assert!(runs.iter().all(|r| r.status == "failed" && r.error.as_deref().is_some_and(|m| m.contains("Server busy"))));
    let t = now().timestamp();
    assert!(!with_db(&e, move |c| Ok(db::auto_empty::is_due(c, t + db::auto_empty::RETRY - 1))));
    assert!(with_db(&e, move |c| Ok(db::auto_empty::is_due(c, t + db::auto_empty::RETRY))));
    e.imap.fail_with(None);
    let runs = run_now(&e, &s).await;
    assert_eq!(runs[0].removed, 1);
    assert!(!with_db(&e, move |c| Ok(db::auto_empty::is_due(c, t + db::auto_empty::RETRY))), "daily again");
}

#[tokio::test(flavor = "multi_thread")]
async fn the_preview_counts_each_folder_and_changes_nothing() {
    let e = env(&[("INBOX", ""), ("Trash", "\\Trash"), ("Junk", "\\Junk")]);
    for (uid, age) in [(1, 40), (2, 20), (3, 2)] {
        put(&e, "Trash", uid, age, None, "<t@example.com>");
    }
    put(&e, "Junk", 1, 2, None, "<j@example.com>");
    let p = preview(&e.imap, &e.creds, &e.dbm, USER, &[(Kind::Trash, 14), (Kind::Junk, 30)], now()).await.unwrap();
    assert_eq!(p.len(), 2);
    assert_eq!((p[0].kind, p[0].folder.as_deref(), p[0].status, p[0].count, p[0].by.as_deref()), ("trash", Some("Trash"), "ok", 2, Some("date")));
    assert_eq!((p[1].kind, p[1].status, p[1].count), ("junk", "ok", 0), "zero is shown too");
    assert_eq!(server_uids(&e, "Trash"), vec![1, 2, 3]);
    assert_eq!(cached_uids(&e, "Trash"), vec![1, 2, 3]);
    assert!(e.imap.expire_calls.lock().unwrap().iter().all(|(_, _, remove)| !remove));
    // The job with the same period takes exactly those.
    let runs = run_now(&e, &settings(&e, Some(14), Some(30))).await;
    assert_eq!((runs[0].removed, runs[1].removed), (2, 0));
    // A missing folder in a preview.
    let e = env(&[("INBOX", ""), ("Trash", "\\Trash")]);
    let p = preview(&e.imap, &e.creds, &e.dbm, USER, &[(Kind::Junk, 7)], now()).await.unwrap();
    assert_eq!((p[0].status, p[0].count), ("missing", 0));
}

/// A fetched message (in the fetch ledger) leaving the Trash is a deliberate
/// deletion; leaving Junk is not, also when Junk has a trash-like name.
#[tokio::test(flavor = "multi_thread")]
async fn deletions_of_fetched_mail_are_recorded_trash_deliberate_junk_not() {
    let e = env(&[("INBOX", ""), ("Trash", "\\Trash"), ("Deleted", "\\Junk")]);
    put(&e, "Trash", 1, 400, None, "<t@example.com>");
    put(&e, "Deleted", 1, 400, None, "<j@example.com>");
    put(&e, "Trash", 2, 400, None, "<not-fetched@example.com>");
    with_db(&e, |c| {
        let f = fa::AccountFields {
            name: "Other".into(),
            host: "imap.example.org".into(),
            port: 993,
            security: "tls".into(),
            username: "alice@example.org".into(),
            auth: "password".into(),
            fetch_spam: true,
            enabled: true,
            apply_filters: true,
            cleanup_days: None,
            backfill_days: None,
            local_login: "alice@example.com".into(),
            deliver_folder: None,
            mirror_deletes: None,
        };
        let account = fa::insert_account_sealed(c, &f, |_| b"sealed".to_vec(), 0)?;
        for id in ["<t@example.com>", "<j@example.com>"] {
            c.execute(
                "INSERT INTO fetch_ledger (account_id, remote_folder, remote_uid, uid_validity, message_key, size, fetched_at, result) VALUES (?2, 'INBOX', 1, 1, ?1, 10, 0, 'append')",
                rusqlite::params![id, account],
            )
            .map_err(|e| e.to_string())?;
        }
        Ok(())
    });
    run_now(&e, &settings(&e, Some(7), Some(7))).await;
    let rows: Vec<(String, String, String)> = with_db(&e, |c| {
        let mut st = c.prepare("SELECT message_key, folder, origin FROM fetch_tombstones ORDER BY message_key").map_err(|e| e.to_string())?;
        let rows = st.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?))).map_err(|e| e.to_string())?;
        rows.collect::<Result<Vec<_>, _>>().map_err(|e| e.to_string())
    });
    assert_eq!(
        rows,
        vec![
            ("<j@example.com>".into(), "Deleted".into(), fa::origin::SERVER.into()),
            ("<t@example.com>".into(), "Trash".into(), fa::origin::TRASH.into()),
        ]
    );
    assert!(rows.iter().all(|(_, _, o)| o != fa::origin::USER));
}

/// Against a real IMAP server, by hand. With the Dovecot image:
///
/// ```text
/// TEST_IMAP_HOST=127.0.0.1 TEST_IMAP_PORT=31143 TEST_IMAP_TLS=false \
/// TEST_IMAP_EMAIL=alice@example.com TEST_IMAP_PASSWORD=pw \
///   cargo test real_imap_expire_before -- --ignored
/// ```
///
/// Works in a new folder of its own, deleted afterwards. With SAVEDATE an
/// old message put there today stays; without it, its received date counts,
/// and another message marked `\Deleted` is never expunged with the old ones.
#[tokio::test]
#[ignore]
async fn real_imap_expire_before() {
    use crate::imap::client::RealImapClient;
    let env = |k: &str| std::env::var(k).expect("TEST_IMAP_* env vars required");
    let creds = ImapCredentials {
        host: env("TEST_IMAP_HOST"),
        port: env("TEST_IMAP_PORT").parse().unwrap(),
        tls: std::env::var("TEST_IMAP_TLS").map_or(true, |v| v != "false"),
        email: env("TEST_IMAP_EMAIL"),
        password: env("TEST_IMAP_PASSWORD"),
    };
    let client = RealImapClient::new(Arc::new(crate::mail_transport::MailTransport {
        imap_connector: async_native_tls::TlsConnector::new(),
        imap_connect_host: creds.host.clone(),
        smtp_connect_host: creds.host.clone(),
        smtp_tls_params: None,
        imap_host: None,
        smtp_host: None,
    }));
    let folder = format!("RaveExpiry{}", Utc::now().timestamp_millis());
    client.create_folder(&creds, &folder).await.unwrap();
    let today = Utc::now();
    let append = |subject: &'static str, age: i64, flags: &'static [&'static str]| {
        let (client, creds, folder) = (&client, &creds, &folder);
        async move {
            let date = (today - Duration::days(age)).format("\"%d-%b-%Y %H:%M:%S +0000\"").to_string();
            let raw = format!("From: bob@example.com\r\nTo: alice@example.com\r\nSubject: {subject}\r\nMessage-ID: <{subject}@example.com>\r\n\r\nHi\r\n");
            client.append_dated(creds, folder, raw.as_bytes(), flags, Some(&date)).await.unwrap();
        }
    };
    append("old", 400, &[]).await;
    append("marked", 0, &["\\Deleted"]).await;
    append("ten-days", 10, &[]).await;
    let uids = || {
        let (client, creds, folder) = (&client, &creds, &folder);
        async move { client.fetch_uids_and_flags(creds, folder).await.unwrap().into_iter().map(|(u, _)| u).collect::<Vec<u32>>() }
    };
    let week = cutoff(today, 7);

    let preview = client.expire_before(&creds, &folder, week, false).await.unwrap();
    if preview.by_save_date {
        assert!(preview.uids.is_empty(), "everything was put there today: {preview:?}");
        // A day ahead: all of it, by UID EXPUNGE.
        let all = client.expire_before(&creds, &folder, (today + Duration::days(1)).date_naive(), true).await.unwrap();
        assert_eq!(all.uids, vec![1, 2, 3]);
        assert!(uids().await.is_empty());
    } else {
        assert_eq!(preview.uids, vec![1, 3], "by received date");
        assert_eq!(uids().await, vec![1, 2, 3], "a preview removes nothing");
        match client.expire_before(&creds, &folder, week, true).await {
            Ok(done) => assert_eq!(done.uids, vec![1, 3]),
            Err(e) => {
                // No UIDPLUS, and "marked" is marked \Deleted: nothing went.
                assert!(e.to_string().contains(EXPIRE_UNSAFE), "{e}");
                assert_eq!(uids().await, vec![1, 2, 3]);
                client.remove_flags(&creds, &folder, 2, &["\\Deleted"]).await.unwrap();
                assert_eq!(client.expire_before(&creds, &folder, week, true).await.unwrap().uids, vec![1, 3]);
            }
        }
        assert_eq!(uids().await, vec![2], "only the old ones went");
    }
    client.delete_folder(&creds, &folder).await.unwrap();
}

/// A clock far ahead of the last run and of the newest mail here deletes nothing.
#[tokio::test(flavor = "multi_thread")]
async fn a_clock_far_ahead_deletes_nothing() {
    let e = env(STANDARD);
    put(&e, "Trash", 1, 40, None, "<t@example.com>");
    settings(&e, Some(7), None);
    let last = now().timestamp();
    with_db(&e, move |c| db::auto_empty::record_run(c, last, (Some(7), None), &[]));
    let s = with_db(&e, db::auto_empty::get);
    let ahead = now() + Duration::days(400);
    let runs = run(&ctx(&e), &s, ahead).await;
    assert_eq!(runs.len(), 1);
    assert_eq!(runs[0].status, "failed");
    assert!(runs[0].error.as_deref().is_some_and(|m| m.contains("clock")));
    assert!(e.imap.expire_calls.lock().unwrap().is_empty(), "the server is not even asked");
    assert_eq!(server_uids(&e, "Trash"), vec![1]);
    assert_eq!(with_db(&e, db::auto_empty::get).last_run_at, Some(last), "not moved into the clock's future");
    // A normal clock goes on.
    assert_eq!(run_now(&e, &s).await[0].removed, 1);
}
