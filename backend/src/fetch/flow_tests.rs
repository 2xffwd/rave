//! Fetching, delivery, cleanup and spam report-back against the in-memory
//! remote server (`fake.rs`) and the mock local IMAP client.

use std::sync::Arc;
use std::time::Duration;

use super::cycle::run_account;
use super::fake::{service, service_with, FakeRemote};
use super::*;
use crate::db::fetch_accounts::{self as fa, AccountFields};
use crate::db::folders::UpsertFolderParams;
use crate::db::messages::UpsertMessageParams;
use crate::imap::client::mock::MockImapClient;

const USER: &str = "ab12cd";

struct Env {
    _tmp: tempfile::TempDir,
    db: Arc<db::pool::DbPoolManager>,
}

fn env() -> Env {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().to_str().unwrap().to_string();
    crate::auth::user_data::provision_user_data(&dir, USER).unwrap();
    let db = Arc::new(db::pool::DbPoolManager::new(dir, 2, Duration::from_secs(600), 10));
    Env { _tmp: tmp, db }
}

fn local_creds() -> ImapCredentials {
    ImapCredentials { host: "mail.here".into(), port: 993, tls: true, email: "anna@here".into(), password: "pw".into() }
}

fn fields(fetch_spam: bool, backfill: Option<u32>) -> AccountFields {
    AccountFields {
        name: "Gmail".into(),
        host: "imap.example.com".into(),
        port: 993,
        security: "tls".into(),
        username: "anna@gmail.example".into(),
        auth: "password".into(),
        fetch_spam,
        enabled: true,
        apply_filters: true,
        cleanup_days: None,
        backfill_days: backfill,
        local_login: "anna@here".into(),
        deliver_folder: None,
        mirror_deletes: None,
    }
}

async fn add_account(svc: &FetchService, f: AccountFields) -> fa::FetchAccount {
    let seal = svc.sealer(USER);
    let created = now() - 3600;
    let id = db::pool::with_user_db(&svc.db, USER, move |c| fa::insert_account_sealed(c, &f, |id| seal(id, b"secret"), created)).await.unwrap();
    svc.load(USER, id).await.unwrap()
}

async fn ledger(svc: &FetchService) -> Vec<(String, String, String)> {
    db::pool::with_user_db(&svc.db, USER, |c| {
        let mut st = c.prepare("SELECT remote_folder, message_key, result FROM fetch_ledger ORDER BY id").unwrap();
        Ok(st.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?))).unwrap().map(Result::unwrap).collect())
    })
    .await
    .unwrap()
}

/// A message in Rave's cache of the mailbox here.
async fn cache(svc: &FetchService, folder: &'static str, uid: u32, message_id: &'static str) {
    db::pool::with_user_db(&svc.db, USER, move |c| {
        let flags = if folder == "Junk" { "\\Junk" } else { "" };
        let known: bool = c.query_row("SELECT EXISTS(SELECT 1 FROM folders WHERE name = ?1)", [folder], |r| r.get(0)).unwrap();
        if !known {
            db::folders::upsert_folder(c, UpsertFolderParams { name: folder, delimiter: Some("/"), parent: None, flags_csv: flags, is_subscribed: true, total_count: 0, unread_count: 0, uid_validity: 1, highest_modseq: 0 })?;
        }
        db::messages::upsert_message(c, folder, uid, UpsertMessageParams { message_id: Some(message_id), in_reply_to: None, references_header: None, subject: "s", from_address: "a@b", from_name: "A", to_json: "[]", cc_json: "[]", date: "2026-01-01T00:00:00Z", date_epoch: 1, flags_csv: "", size: 10, has_attachments: false, snippet: "", reaction: None })
    })
    .await
    .unwrap();
}

/// The copy here of a remote message: same Message-ID, sender, Date and size.
async fn cache_copy(svc: &FetchService, remote: &FakeRemote, rfolder: &str, ruid: u32, folder: &'static str, uid: u32, message_id: &'static str) {
    let (from, date, size) = remote.copy_fields(rfolder, ruid);
    db::pool::with_user_db(&svc.db, USER, move |c| {
        let flags = match folder { "Junk" => "\\Junk", "Sent" => "\\Sent", _ => "" };
        let known: bool = c.query_row("SELECT EXISTS(SELECT 1 FROM folders WHERE name = ?1)", [folder], |r| r.get(0)).unwrap();
        if !known {
            db::folders::upsert_folder(c, UpsertFolderParams { name: folder, delimiter: Some("/"), parent: None, flags_csv: flags, is_subscribed: true, total_count: 0, unread_count: 0, uid_validity: 1, highest_modseq: 0 })?;
        }
        db::messages::upsert_message(c, folder, uid, UpsertMessageParams { message_id: Some(message_id), in_reply_to: None, references_header: None, subject: "s", from_address: &from, from_name: "", to_json: "[]", cc_json: "[]", date: "", date_epoch: date, flags_csv: "", size, has_attachments: false, snippet: "", reaction: None })
    })
    .await
    .unwrap();
}

/// A ledger row as a fetch writes it, for a message at the source.
async fn ledger_row(svc: &FetchService, remote: &FakeRemote, account_id: i64, rfolder: &str, ruid: u32, key: &str, result: &str) {
    let entry = fa::LedgerEntry {
        account_id,
        remote_folder: "INBOX".into(),
        remote_uid: ruid,
        uid_validity: 1,
        message_key: key.into(),
        size: remote.copy_fields(rfolder, ruid).2,
        fetched_at: 0,
        result: result.into(),
    };
    db::pool::with_user_db(&svc.db, USER, move |c| fa::ledger_insert(c, &entry)).await.unwrap();
}

#[tokio::test]
async fn first_connection_fetches_only_new_mail_and_appends_with_internaldate() {
    let e = env();
    let remote = FakeRemote::new();
    remote.add("INBOX", Some("<old1@x>"), "Old", 3, &[]);
    remote.add("INBOX", Some("<old2@x>"), "Old", 1, &["\\Seen"]);
    let local = Arc::new(MockImapClient::new());
    let svc = service_with(Arc::clone(&e.db), remote.clone(), None, local.clone());
    svc.note_session(USER, local_creds());
    let account = add_account(&svc, fields(false, None)).await;

    let r = run_account(&svc, USER, &account).await.unwrap();
    assert_eq!(r.fetched, 0, "mail already there is left alone");
    assert!(local.appended_dated.lock().unwrap().is_empty());

    remote.add("INBOX", Some("<new@x>"), "New", 0, &["\\Seen", "\\Deleted"]);
    let r = run_account(&svc, USER, &account).await.unwrap();
    assert_eq!(r.fetched, 1);
    // Usage counts (crate::internal_stats): the message and its size.
    assert_eq!(e.db.stats().pending(USER, crate::internal_stats::Key::MailFetched), 1);
    assert!(e.db.stats().pending(USER, crate::internal_stats::Key::MailFetchedBytes) > 0);
    let appended = local.appended_dated.lock().unwrap().clone();
    assert_eq!(appended.len(), 1);
    let (folder, raw, flags, date) = &appended[0];
    assert_eq!(folder, "INBOX");
    // The account's name, then the delivery's trust token, which the ledger keeps.
    let text = String::from_utf8_lossy(raw).to_string();
    let token = text.strip_prefix("X-Rave-Fetched-From: Gmail\r\nX-Rave-Fetch-Token: ").and_then(|r| r.split_once("\r\n")).map(|(t, rest)| {
        assert!(rest.starts_with("From: Sender"), "{text}");
        t.to_string()
    });
    let token = token.unwrap_or_else(|| panic!("{text}"));
    assert_eq!(token.len(), 32);
    let stored: Option<String> = db::pool::with_user_db(&svc.db, USER, |c| {
        Ok(c.query_row("SELECT trust_token FROM fetch_ledger WHERE message_key = '<new@x>'", [], |r| r.get(0)).unwrap())
    })
    .await
    .unwrap();
    assert_eq!(stored.as_deref(), Some(token.as_str()));
    assert_eq!(flags, &vec!["\\Seen".to_string()], "only \\Seen, \\Flagged and \\Answered carry over");
    let d = date.as_deref().unwrap();
    assert!(d.starts_with('"') && d.ends_with('"') && d.len() == 28, "INTERNALDATE kept: {d}");
    assert_eq!(ledger(&svc).await, vec![("INBOX".into(), "<new@x>".into(), "append".into())]);

    // Nothing new: nothing fetched again.
    assert_eq!(run_account(&svc, USER, &account).await.unwrap(), cycle::Report::default());
    // Status counts today's mail.
    assert_eq!(db::pool::with_user_db(&svc.db, USER, move |c| Ok(fa::fetched_since(c, account.id, 0))).await.unwrap(), 1);
}

#[tokio::test]
async fn ledger_dedups_by_message_id_and_hash_also_across_uidvalidity() {
    let e = env();
    let remote = FakeRemote::new();
    let local = Arc::new(MockImapClient::new());
    let svc = service_with(Arc::clone(&e.db), remote.clone(), None, local.clone());
    svc.note_session(USER, local_creds());
    let account = add_account(&svc, fields(false, None)).await;
    run_account(&svc, USER, &account).await.unwrap();

    remote.add("INBOX", Some("<a@x>"), "A", 0, &[]);
    remote.add("INBOX", None, "No id", 0, &[]);
    assert_eq!(run_account(&svc, USER, &account).await.unwrap().fetched, 2);
    // The same Message-ID again (a resend, or the copy a spam report brings back).
    remote.add("INBOX", Some("<a@x>"), "A again", 0, &[]);
    let r = run_account(&svc, USER, &account).await.unwrap();
    assert_eq!((r.fetched, r.skipped), (0, 1));

    // The server renumbers the folder: nothing comes twice, new mail still comes.
    remote.renumber("INBOX");
    remote.add("INBOX", Some("<b@x>"), "B", 0, &[]);
    let r = run_account(&svc, USER, &account).await.unwrap();
    assert_eq!(r.fetched, 1);
    assert!(r.skipped >= 2);
    let keys: Vec<String> = ledger(&svc).await.into_iter().map(|l| l.1).collect();
    assert_eq!(keys.len(), 3);
    assert!(keys.iter().any(|k| k.starts_with("hash:")));
    assert_eq!(local.appended_dated.lock().unwrap().len(), 3);
}

#[tokio::test]
async fn backfill_skips_mail_already_here() {
    let e = env();
    let remote = FakeRemote::new();
    let here = remote.add("INBOX", Some("<here@x>"), "Already here", 2, &[]);
    remote.add("INBOX", Some("<elsewhere@x>"), "Only there", 2, &[]);
    let searched = remote.add("INBOX", Some("<searched@x>"), "Here, not cached", 2, &[]);
    remote.add("INBOX", Some("<ancient@x>"), "Too old", 30, &[]);
    // "Archive" is not fully cached: its Message-IDs are searched on the server,
    // and the found message's headers must match too.
    let (from, date, size) = remote.copy_fields("INBOX", searched);
    let header = crate::imap::client::ImapMessageHeader {
        uid: 1, subject: None, from: vec![crate::imap::client::EmailAddress { name: None, address: from }], to: vec![],
        date: None, date_epoch: date, flags: vec![], has_attachments: false, size, message_id: Some("<searched@x>".into()),
        in_reply_to: None, references: None, cc: vec![], reaction: None, fetched_from: None, delivered_to: vec![], arrived: None,
    };
    let local = Arc::new(MockImapClient::new().with_server_message_id("Archive", "<searched@x>").with_headers(vec![header]));
    let svc = service_with(Arc::clone(&e.db), remote.clone(), None, local.clone());
    svc.note_session(USER, local_creds());
    cache_copy(&svc, &remote, "INBOX", here, "INBOX", 1, "<here@x>").await;
    db::pool::with_user_db(&svc.db, USER, |c| db::folders::upsert_folder(c, UpsertFolderParams { name: "Archive", delimiter: Some("/"), parent: None, flags_csv: "", is_subscribed: true, total_count: 5, unread_count: 0, uid_validity: 1, highest_modseq: 0 })).await.unwrap();

    let account = add_account(&svc, fields(false, Some(7))).await;
    let r = run_account(&svc, USER, &account).await.unwrap();
    assert_eq!((r.fetched, r.skipped), (1, 2));
    let appended = local.appended_dated.lock().unwrap().clone();
    assert!(String::from_utf8_lossy(&appended[0].1).contains("Only there"));
    let results: Vec<_> = ledger(&svc).await.into_iter().map(|l| (l.1, l.2)).collect();
    assert!(results.contains(&("<here@x>".into(), "local".into())));
    assert!(results.contains(&("<searched@x>".into(), "local".into())));
    // Done once: the request is cleared.
    assert!(svc.load(USER, account.id).await.unwrap().backfill_days.is_none());
}

#[tokio::test]
async fn backfill_skips_own_notices_filed_outside_sent_without_recording_them() {
    let e = env();
    let remote = FakeRemote::new();
    // A monitoring notice sent as the user, filed into "Homelab" here by a rule.
    let notice = remote.add_from("INBOX", "anna@gmail.example", "<notice@x>", "Disk full", 1);
    let local = Arc::new(MockImapClient::new());
    let svc = service_with(Arc::clone(&e.db), remote.clone(), None, local.clone());
    svc.note_session(USER, local_creds());
    cache_copy(&svc, &remote, "INBOX", notice, "Homelab", 1, "<notice@x>").await;

    let account = add_account(&svc, fields(false, Some(7))).await;
    let r = run_account(&svc, USER, &account).await.unwrap();
    assert_eq!((r.fetched, r.skipped), (0, 1), "not delivered a second time");
    assert!(local.appended_dated.lock().unwrap().is_empty());
    // Not in the ledger: cleanup at the source decides on its own (Sent rule).
    assert!(ledger(&svc).await.iter().all(|l| l.1 != "<notice@x>"));
}

#[tokio::test]
async fn delivers_into_the_chosen_folder_creating_it_and_spam_still_to_junk() {
    let e = env();
    let remote = FakeRemote::gmail();
    let local = Arc::new(MockImapClient::new().with_missing_folder("Work"));
    let svc = service_with(Arc::clone(&e.db), remote.clone(), None, local.clone());
    svc.note_session(USER, local_creds());
    cache(&svc, "Junk", 1, "<unrelated@x>").await;
    let account = add_account(&svc, AccountFields { deliver_folder: Some("Work".into()), ..fields(true, None) }).await;
    run_account(&svc, USER, &account).await.unwrap();

    remote.add("INBOX", Some("<one@x>"), "One", 0, &[]);
    remote.add("INBOX", Some("<two@x>"), "Two", 0, &[]);
    remote.add("[Gmail]/Spam", Some("<spam@x>"), "Spam", 0, &[]);
    let r = run_account(&svc, USER, &account).await.unwrap();
    assert_eq!(r.fetched, 3);
    assert_eq!(local.created_folders.lock().unwrap().clone(), vec!["Work".to_string()], "created once, when missing");
    let folders: Vec<String> = local.appended_dated.lock().unwrap().iter().map(|a| a.0.clone()).collect();
    assert_eq!(folders.iter().filter(|f| *f == "Work").count(), 2);
    assert_eq!(folders.iter().filter(|f| *f == "Junk").count(), 1, "spam still goes to Junk");
    assert!(!folders.contains(&"INBOX".to_string()));
}

#[tokio::test]
async fn with_lmtp_and_filters_sieve_decides_over_the_chosen_folder() {
    let e = env();
    let (port, mut rx) = lmtp::tests::fake_server("250 2.0.0 Saved\r\n").await;
    let remote = FakeRemote::gmail();
    let local = Arc::new(MockImapClient::new());
    let lmtp = LmtpTarget { host: "127.0.0.1".into(), port, recipient: "{login}".into() };
    let svc = service_with(Arc::clone(&e.db), remote.clone(), Some(lmtp), local.clone());
    svc.note_session(USER, local_creds());
    let account = add_account(&svc, AccountFields { deliver_folder: Some("Work".into()), ..fields(false, None) }).await;
    run_account(&svc, USER, &account).await.unwrap();
    remote.add("INBOX", Some("<one@x>"), "One", 0, &[]);
    assert_eq!(run_account(&svc, USER, &account).await.unwrap().fetched, 1);
    assert!(rx.recv().await.is_some(), "delivered over LMTP");
    assert!(local.appended_dated.lock().unwrap().is_empty());
}

/// MAIL_PROXY_LOGIN: the mail server hands the login on to another IMAP
/// server; LMTP would put the mail in the local mailbox nobody reads, so it
/// is stored with APPEND (through the proxy), filters or not.
#[tokio::test]
async fn the_proxied_login_is_stored_by_append_not_lmtp() {
    let e = env();
    let (port, mut rx) = lmtp::tests::fake_server("250 2.0.0 Saved\r\n").await;
    let remote = FakeRemote::gmail();
    let local = Arc::new(MockImapClient::new());
    let lmtp = LmtpTarget { host: "127.0.0.1".into(), port, recipient: "{login}".into() };
    let mut svc = service_with(Arc::clone(&e.db), remote.clone(), Some(lmtp), local.clone());
    svc.lmtp_skip = Some("anna@here".into());
    assert!(svc.lmtp_for(" Anna@Here ").is_none() && svc.lmtp_for("bob@here").is_some());
    svc.note_session(USER, local_creds());
    let account = add_account(&svc, fields(true, None)).await;
    run_account(&svc, USER, &account).await.unwrap();
    remote.add("INBOX", Some("<one@x>"), "One", 0, &[]);
    assert_eq!(run_account(&svc, USER, &account).await.unwrap().fetched, 1);
    assert_eq!(local.appended_dated.lock().unwrap().len(), 1, "stored by APPEND");
    assert!(rx.try_recv().is_err(), "nothing over LMTP");
    // The login is kept for it, as without LMTP.
    assert!(svc.needs_login(&e.db, USER).await);
}

#[tokio::test]
async fn delivers_over_lmtp_and_spam_by_append_to_junk() {
    let e = env();
    let (port, mut rx) = lmtp::tests::fake_server("250 2.0.0 Saved\r\n").await;
    let remote = FakeRemote::gmail();
    let local = Arc::new(MockImapClient::new());
    let lmtp = LmtpTarget { host: "127.0.0.1".into(), port, recipient: "{login}".into() };
    let svc = service_with(Arc::clone(&e.db), remote.clone(), Some(lmtp), local.clone());
    svc.note_session(USER, local_creds());
    cache(&svc, "Junk", 1, "<unrelated@x>").await;
    let account = add_account(&svc, fields(true, None)).await;
    run_account(&svc, USER, &account).await.unwrap();

    remote.add("INBOX", Some("<ham@x>"), "Ham", 0, &[]);
    remote.add("[Gmail]/Spam", Some("<spam@x>"), "Spam", 0, &[]);
    let r = run_account(&svc, USER, &account).await.unwrap();
    assert_eq!(r.fetched, 2);
    let (commands, data) = rx.recv().await.unwrap();
    assert!(commands.contains(&"RCPT TO:<anna@here>".to_string()));
    assert!(data.starts_with(b"X-Rave-Fetched-From: Gmail\r\n"));
    let appended = local.appended_dated.lock().unwrap().clone();
    assert_eq!(appended.len(), 1);
    assert_eq!(appended[0].0, "Junk", "remote spam goes to Junk, past the filters");
    let results: Vec<_> = ledger(&svc).await.into_iter().map(|l| (l.0, l.2)).collect();
    assert!(results.contains(&("INBOX".into(), "lmtp".into())));
    assert!(results.contains(&("[Gmail]/Spam".into(), "append".into())));
}

/// Over LMTP the remote read, starred and answered state travels in
/// X-Rave-Flags for the server's sieve_before script; a copy the message
/// came with (a sender marking their own mail read) is dropped.
#[tokio::test]
async fn lmtp_carries_the_remote_flags_and_drops_a_forged_header() {
    let e = env();
    let (port, mut rx) = lmtp::tests::fake_server("250 2.0.0 Saved\r\n").await;
    let remote = FakeRemote::gmail();
    let lmtp = LmtpTarget { host: "127.0.0.1".into(), port, recipient: "{login}".into() };
    // No login at hand: fetching in the background.
    let svc = service(Arc::clone(&e.db), remote.clone(), Some(lmtp));
    let account = add_account(&svc, fields(false, None)).await;
    run_account(&svc, USER, &account).await.unwrap();

    remote.add("INBOX", Some("<read@x>"), "Read", 0, &["\\Seen", "\\Flagged", "\\Recent"]);
    remote.add("INBOX", Some("<forged@x>"), "Forged\r\nX-Rave-Flags: seen", 0, &[]);
    assert_eq!(run_account(&svc, USER, &account).await.unwrap().fetched, 2);

    let (_, read) = rx.recv().await.unwrap();
    assert!(read.starts_with(b"X-Rave-Flags: seen flagged\r\nX-Rave-Fetched-From: Gmail\r\n"), "{}", String::from_utf8_lossy(&read));
    let (_, forged) = rx.recv().await.unwrap();
    let text = String::from_utf8_lossy(&forged);
    assert!(text.starts_with("X-Rave-Fetched-From: Gmail\r\n"), "{text}");
    assert!(!text.to_ascii_lowercase().contains("x-rave-flags"), "{text}");
}

#[tokio::test]
async fn without_lmtp_or_a_login_mail_waits() {
    let e = env();
    let remote = FakeRemote::new();
    let svc = service(Arc::clone(&e.db), remote.clone(), None);
    let account = add_account(&svc, fields(false, None)).await;
    run_account(&svc, USER, &account).await.unwrap();
    remote.add("INBOX", Some("<w@x>"), "Waits", 0, &[]);
    let err = run_account(&svc, USER, &account).await.unwrap_err();
    assert_eq!(err.code, codes::NEEDS_LOGIN);
    assert!(ledger(&svc).await.is_empty());
    // Once a login is at hand it comes.
    svc.note_session(USER, local_creds());
    assert_eq!(run_account(&svc, USER, &account).await.unwrap().fetched, 1);
}

#[tokio::test]
async fn wrong_password_is_reported() {
    let e = env();
    let remote = FakeRemote::new();
    let svc = service(Arc::clone(&e.db), remote.clone(), None);
    let account = add_account(&svc, fields(false, None)).await;
    remote.state.lock().unwrap().password = "changed".into();
    let err = svc.fetch_now(USER, account.id).await.unwrap_err();
    assert!(err.is_auth());
    let a = svc.load(USER, account.id).await.unwrap();
    assert_eq!(a.last_error_code.as_deref(), Some(codes::AUTH_FAILED));
}

#[tokio::test]
async fn gmail_cleanup_moves_known_mail_from_all_mail_to_trash() {
    let e = env();
    let remote = FakeRemote::gmail();
    let svc = service(Arc::clone(&e.db), remote.clone(), None);
    svc.note_session(USER, local_creds());
    let account = add_account(&svc, fields(false, None)).await;
    // Fetched by Rave (in the ledger), and still here, wherever the user filed it.
    let fetched = remote.add("[Gmail]/All Mail", Some("<fetched@x>"), "Fetched", 20, &[]);
    ledger_row(&svc, &remote, account.id, "[Gmail]/All Mail", fetched, "<fetched@x>", "append").await;
    cache_copy(&svc, &remote, "[Gmail]/All Mail", fetched, "Archive", 7, "<fetched@x>").await;
    // Here from the old scripts (in the cache).
    let local = remote.add("[Gmail]/All Mail", Some("<local@x>"), "Local", 20, &[]);
    cache_copy(&svc, &remote, "[Gmail]/All Mail", local, "INBOX", 1, "<local@x>").await;
    // Sent from Gmail's web mail: never reached this server.
    remote.add("[Gmail]/All Mail", Some("<websent@x>"), "Sent on the web", 20, &[]);
    remote.add("[Gmail]/All Mail", None, "No id", 20, &[]);
    // Too young.
    let young = remote.add("[Gmail]/All Mail", Some("<young@x>"), "Young", 2, &[]);
    cache_copy(&svc, &remote, "[Gmail]/All Mail", young, "INBOX", 2, "<young@x>").await;

    let p = svc.cleanup_now(USER, account.id, Some(7), false).await.unwrap();
    assert_eq!(p.folders, vec!["[Gmail]/All Mail".to_string()]);
    assert_eq!(p.trash.as_deref(), Some("[Gmail]/Trash"));
    assert_eq!((p.by_ledger, p.by_local, p.kept, p.moved), (1, 1, 2, 0));
    assert_eq!(p.kept_examples.len(), 2);
    assert!(remote.state.lock().unwrap().moves.is_empty(), "a preview moves nothing");

    let p = svc.cleanup_now(USER, account.id, Some(7), true).await.unwrap();
    assert_eq!(p.moved, 2);
    {
        let s = remote.state.lock().unwrap();
        assert_eq!(s.moves, vec![("[Gmail]/All Mail".to_string(), vec![fetched, local], "[Gmail]/Trash".to_string())]);
        assert_eq!(s.folders["[Gmail]/All Mail"].messages.len(), 3);
        assert_eq!(s.folders["[Gmail]/Trash"].messages.len(), 2);
        assert!(s.deletes.is_empty());
    }
    assert_eq!(svc.load(USER, account.id).await.unwrap().last_cleanup_moved, Some(2));
    // Usage counts: what was removed at the source, and its size.
    assert_eq!(e.db.stats().pending(USER, crate::internal_stats::Key::SourceRemoved), 2);
    assert!(e.db.stats().pending(USER, crate::internal_stats::Key::SourceRemovedBytes) > 0);
}

/// Without All Mail: INBOX and Sent. Without a trash folder nothing goes
/// (mail at the source is never expunged outright), and the plan says so.
#[tokio::test]
async fn cleanup_without_all_mail_uses_inbox_and_sent_and_needs_a_trash_folder() {
    let e = env();
    let remote = FakeRemote::new();
    remote.folder("Sent", &["\\Sent"]);
    let svc = service(Arc::clone(&e.db), remote.clone(), None);
    let account = add_account(&svc, fields(false, None)).await;
    let a = remote.add("INBOX", Some("<a@x>"), "A", 10, &[]);
    let b = remote.add("Sent", Some("<b@x>"), "B", 10, &[]);
    cache_copy(&svc, &remote, "INBOX", a, "INBOX", 1, "<a@x>").await;
    cache_copy(&svc, &remote, "Sent", b, "Sent", 1, "<b@x>").await;
    let p = svc.cleanup_now(USER, account.id, Some(7), true).await.unwrap();
    assert_eq!(p.folders, vec!["INBOX".to_string(), "Sent".to_string()]);
    assert_eq!((p.trash.as_deref(), p.blocked, p.moved), (None, Some("no_trash"), 0));
    {
        let s = remote.state.lock().unwrap();
        assert!(s.moves.is_empty() && s.deletes.is_empty());
    }
    assert_eq!((remote.uids("INBOX"), remote.uids("Sent")), (vec![a], vec![b]));

    remote.folder("Trash", &["\\Trash"]);
    let p = svc.cleanup_now(USER, account.id, Some(7), true).await.unwrap();
    assert_eq!((p.trash.as_deref(), p.blocked, p.moved), (Some("Trash"), None, 2));
    assert_eq!(
        moves(&remote),
        vec![("INBOX".to_string(), vec![a], "Trash".to_string()), ("Sent".to_string(), vec![b], "Trash".to_string())]
    );
}

/// A server with neither MOVE nor UIDPLUS: moving would need a plain
/// EXPUNGE, which also removes what another mail program marked \Deleted.
/// Nothing is moved by cleanup, mirroring or a spam report; with UIDPLUS
/// (no MOVE) only the chosen messages go, by UID EXPUNGE.
#[tokio::test]
async fn without_move_or_uidplus_nothing_is_moved_and_other_deleted_mail_stays() {
    for uidplus in [false, true] {
        let e = env();
        let remote = FakeRemote::new();
        remote.folder("Trash", &["\\Trash"]);
        remote.state.lock().unwrap().capabilities = if uidplus { vec!["IMAP4REV1".into(), "UIDPLUS".into()] } else { vec!["IMAP4REV1".into()] };
        let svc = service(Arc::clone(&e.db), remote.clone(), None);
        let account = add_account(&svc, AccountFields { cleanup_days: Some(7), ..fields(false, None) }).await;
        // Marked \Deleted by another mail program, not expunged yet.
        let marked = remote.add("INBOX", Some("<marked@x>"), "Marked", 30, &["\\Deleted"]);
        let old = remote.add("INBOX", Some("<old@x>"), "Old", 20, &[]);
        ledger_row(&svc, &remote, account.id, "INBOX", old, "<old@x>", "lmtp").await;
        cache_copy(&svc, &remote, "INBOX", old, "INBOX", 1, "<old@x>").await;
        let fresh = remote.add("INBOX", Some("<fresh@x>"), "Fresh", 1, &[]);
        ledger_row(&svc, &remote, account.id, "INBOX", fresh, "<fresh@x>", "lmtp").await;
        cache_copy(&svc, &remote, "INBOX", fresh, "INBOX", 2, "<fresh@x>").await;
        delete_for_good(&svc, "INBOX", 2, now()).await;
        let account = mirror_level(&svc, account.id, fa::mirror::DELETED, now() - 60).await;

        let p = svc.cleanup_now(USER, account.id, Some(7), true).await.unwrap();
        run_account(&svc, USER, &account).await.unwrap();
        let account = svc.load(USER, account.id).await.unwrap();
        if uidplus {
            assert_eq!((p.blocked, p.moved), (None, 1));
            assert_eq!(remote.uids("INBOX"), vec![marked], "only the chosen ones were expunged");
            assert_eq!(remote.uids("Trash").len(), 2);
            assert_eq!(remote.state.lock().unwrap().deletes, vec![("INBOX".to_string(), vec![old]), ("INBOX".to_string(), vec![fresh])]);
            assert_eq!(account.mirror_blocked, None);
        } else {
            assert_eq!((p.blocked, p.moved), (Some("no_move"), 0));
            assert_eq!(remote.uids("INBOX"), vec![marked, old, fresh], "nothing expunged, the marked one included");
            assert!(remote.uids("Trash").is_empty());
            assert!(remote.state.lock().unwrap().deletes.is_empty());
            // Noted on the account; the deletion waits, unsettled.
            assert_eq!(account.mirror_blocked.as_deref(), Some("no_move"));
            assert!(mirror_results(&svc).await.iter().all(|(_, r)| r.is_none()));
            let m = svc.cleanup_now(USER, account.id, None, false).await.unwrap().mirror.unwrap();
            assert_eq!((m.blocked, m.deleted), (Some("no_move"), 0));
        }
    }
}

#[tokio::test]
async fn spam_moves_here_are_reported_both_ways_without_a_loop() {
    let e = env();
    let remote = FakeRemote::gmail();
    let local = Arc::new(MockImapClient::new());
    let svc = service_with(Arc::clone(&e.db), remote.clone(), None, local.clone());
    svc.note_session(USER, local_creds());
    let account = add_account(&svc, fields(true, None)).await;
    run_account(&svc, USER, &account).await.unwrap();
    remote.add("INBOX", Some("<s@x>"), "Buy now", 0, &[]);
    assert_eq!(run_account(&svc, USER, &account).await.unwrap().fetched, 1);

    // The sync caches it in INBOX: first sight only notes the place.
    cache(&svc, "INBOX", 7, "<s@x>").await;
    svc.report_spam_changes(USER).await;
    assert!(remote.state.lock().unwrap().moves.is_empty());

    // Moved to Junk here (by Rave or any mail program): reported.
    db::pool::with_user_db(&svc.db, USER, |c| db::messages::delete_message(c, "INBOX", 7)).await.unwrap();
    cache(&svc, "Junk", 3, "<s@x>").await;
    svc.report_spam_changes(USER).await;
    assert_eq!(remote.uids("INBOX").len(), 0);
    assert_eq!(remote.uids("[Gmail]/Spam").len(), 1);
    // Reported once.
    svc.report_spam_changes(USER).await;
    assert_eq!(remote.state.lock().unwrap().moves.len(), 1);

    // It is now in the source's spam folder: not fetched again.
    let r = run_account(&svc, USER, &account).await.unwrap();
    assert_eq!(r.fetched, 0);
    assert_eq!(local.appended_dated.lock().unwrap().len(), 1);

    // Not spam after all: back to the source's INBOX.
    db::pool::with_user_db(&svc.db, USER, |c| db::messages::delete_message(c, "Junk", 3)).await.unwrap();
    cache(&svc, "INBOX", 8, "<s@x>").await;
    svc.report_spam_changes(USER).await;
    assert_eq!(remote.uids("INBOX").len(), 1);
    assert_eq!(remote.uids("[Gmail]/Spam").len(), 0);
}

#[tokio::test]
async fn mail_filed_in_junk_here_on_delivery_is_not_reported() {
    let e = env();
    let remote = FakeRemote::gmail();
    let svc = service(Arc::clone(&e.db), remote.clone(), None);
    svc.note_session(USER, local_creds());
    let account = add_account(&svc, fields(false, None)).await;
    run_account(&svc, USER, &account).await.unwrap();
    remote.add("INBOX", Some("<f@x>"), "Filtered", 0, &[]);
    run_account(&svc, USER, &account).await.unwrap();
    // The server's own filter put it in Junk.
    cache(&svc, "Junk", 1, "<f@x>").await;
    svc.report_spam_changes(USER).await;
    assert!(remote.state.lock().unwrap().moves.is_empty());
}

#[tokio::test]
async fn an_unsafe_message_id_does_not_stop_spam_reports() {
    let e = env();
    let remote = FakeRemote::gmail();
    let svc = service(Arc::clone(&e.db), remote.clone(), None);
    svc.note_session(USER, local_creds());
    let account = add_account(&svc, fields(false, None)).await;
    remote.add("INBOX", Some("<good@x>"), "Good", 0, &[]);
    // A row from before the check, with a folded (CRLF) Message-ID.
    let id = account.id;
    db::pool::with_user_db(&svc.db, USER, move |c| {
        for key in ["<bad@x>\r\n x", "<good@x>"] {
            c.execute(
                "INSERT INTO fetch_ledger (account_id, remote_folder, remote_uid, uid_validity, message_key, size, fetched_at, result, local_state)
                 VALUES (?1, 'INBOX', 1, 1, ?2, 1, strftime('%s','now'), 'append', 'ham')",
                rusqlite::params![id, key],
            )
            .unwrap();
        }
        Ok(())
    })
    .await
    .unwrap();
    cache(&svc, "Junk", 1, "<bad@x>\r\n x").await;
    cache(&svc, "Junk", 2, "<good@x>").await;
    svc.report_spam_changes(USER).await;
    assert_eq!(remote.uids("[Gmail]/Spam").len(), 1, "the good one is still reported");
    // The bad one is settled, not retried every minute.
    let states: Vec<Option<String>> = db::pool::with_user_db(&svc.db, USER, |c| {
        let mut st = c.prepare("SELECT local_state FROM fetch_ledger ORDER BY id").unwrap();
        Ok(st.query_map([], |r| r.get(0)).unwrap().map(Result::unwrap).collect())
    })
    .await
    .unwrap();
    assert_eq!(states, vec![Some("spam".to_string()), Some("spam".to_string())]);
}

/// A message the server here refused (or one too large) stays at the source:
/// cleanup keeps it and says why, and the account shows it.
#[tokio::test]
async fn cleanup_keeps_mail_that_was_never_delivered() {
    let e = env();
    let remote = FakeRemote::gmail();
    let svc = service(Arc::clone(&e.db), remote.clone(), None);
    let account = add_account(&svc, fields(false, None)).await;
    let refused = remote.add("[Gmail]/All Mail", Some("<refused@x>"), "Refused", 20, &[]);
    ledger_row(&svc, &remote, account.id, "[Gmail]/All Mail", refused, "<refused@x>", "rejected: 554 5.6.0 Message too big").await;
    let big = remote.add("[Gmail]/All Mail", Some("<big@x>"), "Big", 20, &[]);
    ledger_row(&svc, &remote, account.id, "[Gmail]/All Mail", big, "<big@x>", "skipped: too large (80.0 MB)").await;
    let p = svc.cleanup_now(USER, account.id, Some(7), true).await.unwrap();
    assert_eq!((p.by_ledger, p.not_delivered, p.kept, p.moved), (0, 2, 2, 0));
    assert!(p.kept_examples.iter().all(|k| k.reason == "not_delivered"));
    assert!(p.kept_examples.iter().any(|k| k.detail.as_deref() == Some("rejected: 554 5.6.0 Message too big")));
    assert!(remote.state.lock().unwrap().moves.is_empty());
    let id = account.id;
    let nd = db::pool::with_user_db(&svc.db, USER, move |c| Ok(fa::not_delivered(c, id))).await.unwrap();
    assert_eq!(nd.0, 2);
}

/// Someone who knows the Message-ID of the user's sent mail sends a forged
/// copy to the user: it lands in the Inbox and must not get the real sent
/// mail at the source thrown away. Neither must a copy from another sender.
#[tokio::test]
async fn a_forged_message_id_does_not_clean_up_real_mail() {
    let e = env();
    let remote = FakeRemote::gmail();
    let svc = service(Arc::clone(&e.db), remote.clone(), None);
    let account = add_account(&svc, fields(false, None)).await;
    // The user's own sent mail at the source; the forged copy here is in INBOX.
    let sent = remote.add_from("[Gmail]/All Mail", "Anna <anna@gmail.example>", "<sent@x>", "Offert", 20);
    cache_copy(&svc, &remote, "[Gmail]/All Mail", sent, "INBOX", 1, "<sent@x>").await;
    // Mail from someone else; the copy here has another sender.
    let other = remote.add("[Gmail]/All Mail", Some("<other@x>"), "Other", 20, &[]);
    cache_copy(&svc, &remote, "[Gmail]/All Mail", other, "INBOX", 2, "<other@x>").await;
    db::pool::with_user_db(&svc.db, USER, |c| {
        c.execute("UPDATE messages SET from_address = 'mallory@example.com' WHERE message_id = '<other@x>'", []).unwrap();
        Ok(())
    })
    .await
    .unwrap();
    // A ledger row of the same ID but another message (size) does not count either.
    let twin = remote.add("[Gmail]/All Mail", Some("<twin@x>"), "Twin", 20, &[]);
    ledger_row(&svc, &remote, account.id, "[Gmail]/All Mail", twin, "<twin@x>", "append").await;
    db::pool::with_user_db(&svc.db, USER, |c| {
        c.execute("UPDATE fetch_ledger SET size = size + 50000 WHERE message_key = '<twin@x>'", []).unwrap();
        Ok(())
    })
    .await
    .unwrap();
    let p = svc.cleanup_now(USER, account.id, Some(7), false).await.unwrap();
    assert_eq!((p.by_ledger, p.by_local, p.kept), (0, 0, 3), "{p:?}");

    // The real copy in Sent here does count.
    cache_copy(&svc, &remote, "[Gmail]/All Mail", sent, "Sent", 9, "<sent@x>").await;
    let p = svc.cleanup_now(USER, account.id, Some(7), false).await.unwrap();
    assert_eq!((p.by_local, p.kept), (1, 2));
}

/// The ledger alone does not trash mail at the source: the copy here must
/// still be here (in any folder, also mail from the user's own address), or
/// have been deleted on purpose (for good in Rave, or from the Trash). One
/// that is just gone, or deleted outside the Trash by another mail program,
/// keeps the source copy, and the preview says which.
#[tokio::test]
async fn cleanup_needs_the_copy_here_or_a_deliberate_deletion() {
    let e = env();
    let remote = FakeRemote::gmail();
    let svc = service(Arc::clone(&e.db), remote.clone(), None);
    let account = add_account(&svc, fields(false, None)).await;
    let mut uids = Vec::new();
    for (i, id) in ["<here@x>", "<gone@x>", "<deleted@x>", "<elsewhere@x>", "<trash@x>", "<self@x>", "<pending@x>"].into_iter().enumerate() {
        let uid = if id == "<self@x>" {
            remote.add_from("[Gmail]/All Mail", "Anna <anna@gmail.example>", id, "To myself", 20)
        } else {
            remote.add("[Gmail]/All Mail", Some(id), id, 20, &[])
        };
        let result = if id == "<pending@x>" { "pending" } else { "append" };
        ledger_row(&svc, &remote, account.id, "[Gmail]/All Mail", uid, id, result).await;
        if id != "<gone@x>" && id != "<pending@x>" {
            let folder = if id == "<trash@x>" { "Trash" } else { "INBOX" };
            cache_copy(&svc, &remote, "[Gmail]/All Mail", uid, folder, i as u32 + 1, id).await;
        }
        uids.push(uid);
    }
    db::pool::with_user_db(&svc.db, USER, |c| {
        c.execute("UPDATE folders SET flags = '\\Trash' WHERE name = 'Trash'", []).unwrap();
        // Deleted for good in Rave.
        fa::record_deleted(c, "INBOX", Some(&[3]), fa::origin::USER, 0)?;
        // Vanished on the server: from INBOX (another mail program), and from the Trash.
        fa::record_vanished(c, "INBOX", &[4], 0)?;
        fa::record_vanished(c, "Trash", &[5], 0)?;
        c.execute("DELETE FROM messages WHERE uid IN (3, 4, 5)", []).unwrap();
        Ok(())
    })
    .await
    .unwrap();

    let p = svc.cleanup_now(USER, account.id, Some(7), false).await.unwrap();
    assert_eq!((p.by_ledger, p.by_deleted, p.missing_here, p.not_delivered, p.kept), (2, 2, 2, 1, 3), "{p:?}");
    let reason = |subject: &str| p.kept_examples.iter().find(|k| k.subject == subject).map(|k| k.reason);
    assert_eq!(reason("<gone@x>"), Some("missing_here"));
    assert_eq!(reason("<elsewhere@x>"), Some("deleted_elsewhere"));
    assert_eq!(reason("<pending@x>"), Some("not_delivered"));

    let p = svc.cleanup_now(USER, account.id, Some(7), true).await.unwrap();
    assert_eq!(p.moved, 4);
    let moved = remote.state.lock().unwrap().moves[0].1.clone();
    assert_eq!(moved, vec![uids[0], uids[2], uids[4], uids[5]]);
}

/// A tombstone is only written for mail the ledger has, and only one of the
/// same message counts (a forged copy's deletion is another sender).
#[tokio::test]
async fn deletion_records_are_kept_for_fetched_mail_only() {
    let e = env();
    let remote = FakeRemote::gmail();
    let svc = service(Arc::clone(&e.db), remote.clone(), None);
    let account = add_account(&svc, fields(false, None)).await;
    let fetched = remote.add("[Gmail]/All Mail", Some("<f@x>"), "F", 20, &[]);
    ledger_row(&svc, &remote, account.id, "[Gmail]/All Mail", fetched, "<f@x>", "lmtp").await;
    cache_copy(&svc, &remote, "[Gmail]/All Mail", fetched, "INBOX", 1, "<f@x>").await;
    cache(&svc, "INBOX", 2, "<not-fetched@x>").await;
    let n = db::pool::with_user_db(&svc.db, USER, |c| fa::record_deleted(c, "INBOX", None, fa::origin::USER, 0)).await.unwrap();
    assert_eq!(n, 1);
    // Another message of that ID (a forgery from someone else) deleted for good.
    db::pool::with_user_db(&svc.db, USER, |c| {
        c.execute("UPDATE fetch_tombstones SET from_address = 'mallory@example.com'", []).unwrap();
        c.execute("DELETE FROM messages", []).unwrap();
        Ok(())
    })
    .await
    .unwrap();
    let p = svc.cleanup_now(USER, account.id, Some(7), false).await.unwrap();
    assert_eq!((p.by_deleted, p.missing_here), (0, 1));
}

/// Delivery and its ledger result are two steps. A crash between them leaves
/// the row `pending`: the next run finds the message here and records it,
/// instead of delivering it twice; one that did not arrive is delivered again.
#[tokio::test]
async fn a_crash_between_delivery_and_ledger_is_checked_not_redelivered() {
    let e = env();
    let remote = FakeRemote::new();
    let local = Arc::new(MockImapClient::new());
    let svc = service_with(Arc::clone(&e.db), remote.clone(), None, local.clone());
    svc.note_session(USER, local_creds());
    let account = add_account(&svc, fields(false, None)).await;
    run_account(&svc, USER, &account).await.unwrap();
    let arrived = remote.add("INBOX", Some("<arrived@x>"), "Arrived", 0, &[]);
    let lost = remote.add("INBOX", Some("<lost@x>"), "Lost", 0, &[]);
    // The crash: both rows pending, only the first message delivered here.
    for (uid, key) in [(arrived, "<arrived@x>"), (lost, "<lost@x>")] {
        ledger_row(&svc, &remote, account.id, "INBOX", uid, key, "pending").await;
    }
    cache_copy(&svc, &remote, "INBOX", arrived, "INBOX", 1, "<arrived@x>").await;
    let p = svc.cleanup_now(USER, account.id, Some(0), false).await.unwrap();
    assert_eq!(p.by_ledger + p.by_local + p.by_deleted, 0, "pending never counts for cleanup");

    let r = run_account(&svc, USER, &account).await.unwrap();
    assert_eq!((r.fetched, r.skipped), (1, 1));
    let appended = local.appended_dated.lock().unwrap().clone();
    assert_eq!(appended.len(), 1);
    assert!(String::from_utf8_lossy(&appended[0].1).contains("<lost@x>"));
    let mut rows = ledger(&svc).await;
    rows.sort();
    assert_eq!(rows, vec![("INBOX".into(), "<arrived@x>".into(), "local".into()), ("INBOX".into(), "<lost@x>".into(), "append".into())]);
}

#[tokio::test]
async fn cleanup_skips_a_folder_renumbered_before_the_move() {
    let e = env();
    let remote = FakeRemote::gmail();
    let svc = service(Arc::clone(&e.db), remote.clone(), None);
    let account = add_account(&svc, fields(false, None)).await;
    let m = remote.add("[Gmail]/All Mail", Some("<m@x>"), "M", 20, &[]);
    ledger_row(&svc, &remote, account.id, "[Gmail]/All Mail", m, "<m@x>", "append").await;
    cache_copy(&svc, &remote, "[Gmail]/All Mail", m, "INBOX", 1, "<m@x>").await;
    // Planned on the first SELECT, renumbered by the second.
    remote.state.lock().unwrap().renumber_on_select = Some(("[Gmail]/All Mail".into(), 2));
    let p = svc.cleanup_now(USER, account.id, Some(7), true).await.unwrap();
    assert_eq!((p.by_ledger, p.moved), (1, 0));
    assert!(remote.state.lock().unwrap().moves.is_empty());
}

/// The LMTP server refuses the recipient (wrong LMTP_RECIPIENT): a setup
/// error. Nothing is recorded, so the mail comes once the setup is fixed.
#[tokio::test]
async fn a_refused_lmtp_recipient_stops_without_recording() {
    let e = env();
    let (port, _rx) = lmtp::tests::fake_server("250 2.0.0 Saved\r\n").await;
    let remote = FakeRemote::new();
    let lmtp = LmtpTarget { host: "127.0.0.1".into(), port, recipient: "nobody@{local}".into() };
    let svc = service(Arc::clone(&e.db), remote.clone(), Some(lmtp));
    let account = add_account(&svc, fields(false, None)).await;
    run_account(&svc, USER, &account).await.unwrap();
    remote.add("INBOX", Some("<a@x>"), "A", 0, &[]);
    let err = svc.fetch_now(USER, account.id).await.unwrap_err();
    assert_eq!(err.code, codes::RECIPIENT_REFUSED);
    assert!(ledger(&svc).await.is_empty());
    assert_eq!(svc.load(USER, account.id).await.unwrap().last_error_code.as_deref(), Some(codes::RECIPIENT_REFUSED));
}

/// A full mailbox (552 5.2.2) is temporary: nothing recorded, retried later.
/// A message refused for itself is recorded as rejected and stays at the source.
#[tokio::test]
async fn lmtp_quota_is_temporary_and_a_refused_message_is_recorded() {
    let e = env();
    let remote = FakeRemote::new();
    let (port, _rx) = lmtp::tests::fake_server("552 5.2.2 <anna@here> Mailbox is full\r\n").await;
    let svc = service(Arc::clone(&e.db), remote.clone(), Some(LmtpTarget { host: "127.0.0.1".into(), port, recipient: "{login}".into() }));
    let account = add_account(&svc, fields(false, None)).await;
    run_account(&svc, USER, &account).await.unwrap();
    remote.add("INBOX", Some("<a@x>"), "A", 0, &[]);
    let err = run_account(&svc, USER, &account).await.unwrap_err();
    assert_eq!(err.code, crate::error::codes::QUOTA_EXCEEDED);
    assert!(ledger(&svc).await.is_empty());

    let (port, _rx) = lmtp::tests::fake_server("554 5.6.0 Message refused\r\n").await;
    let svc = service(Arc::clone(&e.db), remote.clone(), Some(LmtpTarget { host: "127.0.0.1".into(), port, recipient: "{login}".into() }));
    let r = run_account(&svc, USER, &account).await.unwrap();
    assert_eq!((r.fetched, r.rejected), (0, 1));
    assert_eq!(ledger(&svc).await[0].2, "rejected: 554 5.6.0 Message refused");
}

/// Messages over the size limit are not downloaded, also when RFC822.SIZE
/// understates them; they are recorded and never cleaned up.
#[tokio::test]
async fn too_large_messages_stay_at_the_source() {
    let e = env();
    let remote = FakeRemote::new();
    let local = Arc::new(MockImapClient::new());
    let mut svc = service_with(Arc::clone(&e.db), remote.clone(), None, local.clone());
    svc.max_message_bytes = 300;
    svc.note_session(USER, local_creds());
    let account = add_account(&svc, fields(false, None)).await;
    run_account(&svc, USER, &account).await.unwrap();
    let big = remote.add("INBOX", Some("<big@x>"), &"x".repeat(400), 0, &[]);
    let liar = remote.add("INBOX", Some("<liar@x>"), &"y".repeat(400), 0, &[]);
    remote.state.lock().unwrap().folders.get_mut("INBOX").unwrap().messages.get_mut(&liar).unwrap().reported_size = Some(100);
    remote.add("INBOX", Some("<small@x>"), "small", 0, &[]);
    let r = run_account(&svc, USER, &account).await.unwrap();
    assert_eq!((r.fetched, r.too_large), (1, 2));
    assert_eq!(local.appended_dated.lock().unwrap().len(), 1);
    let results: Vec<String> = ledger(&svc).await.into_iter().map(|l| l.2).collect();
    assert_eq!(results.iter().filter(|r| r.starts_with("skipped: too large")).count(), 2);
    let _ = big;
    // Not fetched again either.
    assert_eq!(run_account(&svc, USER, &account).await.unwrap(), cycle::Report::default());
}

/// Message bodies are downloaded only with a permit from the server-wide
/// limit (FETCH_MAX_PARALLEL_DOWNLOADS): with none free, the fetch waits.
#[tokio::test]
async fn downloads_wait_for_the_server_wide_limit() {
    let e = env();
    let remote = FakeRemote::new();
    let local = Arc::new(MockImapClient::new());
    let mut svc = service_with(Arc::clone(&e.db), remote.clone(), None, local.clone());
    svc.downloads = Arc::new(tokio::sync::Semaphore::new(1));
    svc.note_session(USER, local_creds());
    let account = add_account(&svc, fields(false, None)).await;
    run_account(&svc, USER, &account).await.unwrap();
    remote.add("INBOX", Some("<w@x>"), "Waits", 0, &[]);
    let held = svc.downloads.clone().acquire_owned().await.unwrap();
    let blocked = tokio::time::timeout(std::time::Duration::from_millis(300), run_account(&svc, USER, &account)).await;
    assert!(blocked.is_err(), "waits while no permit is free");
    assert!(local.appended_dated.lock().unwrap().is_empty());
    drop(held);
    assert_eq!(run_account(&svc, USER, &account).await.unwrap().fetched, 1);
}

/// A send-as alias that is no Rave identity: Gmail's All Mail mixes sent and
/// received mail, so the senders of the source's Sent folder count as the
/// user's own, and a forged copy here in the Inbox does not count.
#[tokio::test]
async fn an_alias_seen_in_the_source_sent_folder_needs_a_sent_copy() {
    let e = env();
    let remote = FakeRemote::gmail();
    let svc = service(Arc::clone(&e.db), remote.clone(), None);
    let account = add_account(&svc, fields(false, None)).await;
    remote.add_from("[Gmail]/Sent Mail", "Anna <henrik@alias.example>", "<recent@x>", "Recent", 1);
    let sent = remote.add_from("[Gmail]/All Mail", "Anna <henrik@alias.example>", "<old@x>", "Old offer", 20);
    cache_copy(&svc, &remote, "[Gmail]/All Mail", sent, "INBOX", 1, "<old@x>").await;
    let p = svc.cleanup_now(USER, account.id, Some(7), false).await.unwrap();
    assert_eq!((p.by_local, p.kept), (0, 1), "{p:?}");
    cache_copy(&svc, &remote, "[Gmail]/All Mail", sent, "Sent", 2, "<old@x>").await;
    let p = svc.cleanup_now(USER, account.id, Some(7), false).await.unwrap();
    assert_eq!((p.by_local, p.kept), (1, 0));
}

/// Without All Mail: whatever is in the source's Sent folder needs its copy
/// in Sent here, also from an address Rave does not know.
#[tokio::test]
async fn mail_in_the_source_sent_folder_needs_a_sent_copy() {
    let e = env();
    let remote = FakeRemote::new();
    remote.folder("Sent", &["\\Sent"]);
    remote.folder("Trash", &["\\Trash"]);
    let svc = service(Arc::clone(&e.db), remote.clone(), None);
    let account = add_account(&svc, fields(false, None)).await;
    let m = remote.add_from("Sent", "Someone <someone@unknown.example>", "<s@x>", "Sent from the web", 20);
    cache_copy(&svc, &remote, "Sent", m, "INBOX", 1, "<s@x>").await;
    let p = svc.cleanup_now(USER, account.id, Some(7), false).await.unwrap();
    assert_eq!((p.by_local, p.kept), (0, 1));
}

// ---------------------------------------------------------------------------
// Delete at the source too (`mirror`)
// ---------------------------------------------------------------------------

/// Turn mirroring on at a level, as from `since`.
async fn mirror_level(svc: &FetchService, id: i64, level: &'static str, since: i64) -> fa::FetchAccount {
    db::pool::with_user_db(&svc.db, USER, move |c| {
        c.execute("UPDATE fetch_accounts SET mirror_deletes = ?2, mirror_since = ?3 WHERE id = ?1", rusqlite::params![id, level, since]).unwrap();
        Ok(())
    })
    .await
    .unwrap();
    svc.load(USER, id).await.unwrap()
}

/// Delete a cached message for good in Rave at `at` (Delete forever).
async fn delete_for_good(svc: &FetchService, folder: &'static str, uid: u32, at: i64) {
    db::pool::with_user_db(&svc.db, USER, move |c| {
        fa::record_deleted(c, folder, Some(&[uid]), fa::origin::USER, at)?;
        c.execute("DELETE FROM messages WHERE folder = ?1 AND uid = ?2", rusqlite::params![folder, uid]).unwrap();
        Ok(())
    })
    .await
    .unwrap();
}

/// Each ledger row's mirror result, by key.
async fn mirror_results(svc: &FetchService) -> Vec<(String, Option<String>)> {
    db::pool::with_user_db(&svc.db, USER, |c| {
        let mut st = c.prepare("SELECT message_key, mirror_result FROM fetch_ledger ORDER BY id").unwrap();
        Ok(st.query_map([], |r| Ok((r.get(0)?, r.get(1)?))).unwrap().map(Result::unwrap).collect())
    })
    .await
    .unwrap()
}

fn moves(remote: &FakeRemote) -> Vec<(String, Vec<u32>, String)> {
    remote.state.lock().unwrap().moves.clone()
}

#[tokio::test]
async fn a_deletion_for_good_goes_to_the_gmail_trash_on_the_next_run_whatever_its_age() {
    let e = env();
    let remote = FakeRemote::gmail();
    let svc = service(Arc::clone(&e.db), remote.clone(), None);
    let account = add_account(&svc, fields(false, None)).await;
    let since = now() - 60;
    // Fetched long ago; cleanup by age is off.
    let old = remote.add("[Gmail]/All Mail", Some("<old@x>"), "Old", 400, &[]);
    ledger_row(&svc, &remote, account.id, "[Gmail]/All Mail", old, "<old@x>", "append").await;
    cache_copy(&svc, &remote, "[Gmail]/All Mail", old, "INBOX", 1, "<old@x>").await;
    // Deleted for good before mirroring was turned on: stays at the source.
    let early = remote.add("[Gmail]/All Mail", Some("<early@x>"), "Early", 3, &[]);
    ledger_row(&svc, &remote, account.id, "[Gmail]/All Mail", early, "<early@x>", "lmtp").await;
    cache_copy(&svc, &remote, "[Gmail]/All Mail", early, "INBOX", 2, "<early@x>").await;
    delete_for_good(&svc, "INBOX", 1, now()).await;
    delete_for_good(&svc, "INBOX", 2, since - 10).await;

    // Off: nothing, and the source is not even looked at.
    run_account(&svc, USER, &account).await.unwrap();
    assert!(moves(&remote).is_empty());
    assert!(!remote.state.lock().unwrap().selects.contains_key("[Gmail]/All Mail"));

    let account = mirror_level(&svc, account.id, fa::mirror::DELETED, since).await;
    // The preview shows what goes, and moves nothing.
    let p = svc.cleanup_now(USER, account.id, None, false).await.unwrap();
    let m = p.mirror.clone().unwrap();
    assert_eq!((m.deleted, m.trashed, m.gone, m.different, m.moved), (1, 0, 0, 0, 0), "{m:?}");
    assert_eq!(m.trash.as_deref(), Some("[Gmail]/Trash"));
    assert_eq!((m.items[0].subject.as_str(), m.items[0].reason), ("Old", "deleted"));
    assert!(p.folders.is_empty(), "no cleanup by age asked for");
    assert!(moves(&remote).is_empty());
    assert_eq!(mirror_results(&svc).await[0].1, None, "a preview settles nothing");

    // From All Mail, so every label goes.
    run_account(&svc, USER, &account).await.unwrap();
    assert_eq!(moves(&remote), vec![("[Gmail]/All Mail".to_string(), vec![old], "[Gmail]/Trash".to_string())]);
    assert_eq!(mirror_results(&svc).await, vec![("<old@x>".into(), Some("moved".into())), ("<early@x>".into(), None)]);
    // Done once: the next runs leave it.
    run_account(&svc, USER, &account).await.unwrap();
    assert_eq!(moves(&remote).len(), 1);
    assert!(remote.state.lock().unwrap().deletes.is_empty());
}

#[tokio::test]
async fn the_trash_level_mirrors_mail_in_the_trash_here_unless_it_was_moved_back() {
    let e = env();
    let remote = FakeRemote::gmail();
    let svc = service(Arc::clone(&e.db), remote.clone(), None);
    let account = add_account(&svc, fields(false, None)).await;
    let account = mirror_level(&svc, account.id, fa::mirror::DELETED, now() - 60).await;
    let a = remote.add("[Gmail]/All Mail", Some("<a@x>"), "A", 2, &[]);
    ledger_row(&svc, &remote, account.id, "[Gmail]/All Mail", a, "<a@x>", "append").await;
    cache_copy(&svc, &remote, "[Gmail]/All Mail", a, "Trash", 1, "<a@x>").await;
    // Moved to the Trash, then back to the Inbox before the run.
    let b = remote.add("[Gmail]/All Mail", Some("<b@x>"), "B", 2, &[]);
    ledger_row(&svc, &remote, account.id, "[Gmail]/All Mail", b, "<b@x>", "append").await;
    cache_copy(&svc, &remote, "[Gmail]/All Mail", b, "INBOX", 2, "<b@x>").await;

    // Deleted for good only: the Trash here does not count.
    run_account(&svc, USER, &account).await.unwrap();
    assert!(moves(&remote).is_empty());

    let account = mirror_level(&svc, account.id, fa::mirror::TRASH, now() - 60).await;
    let m = svc.cleanup_now(USER, account.id, None, false).await.unwrap().mirror.unwrap();
    assert_eq!((m.deleted, m.trashed), (0, 1));
    assert_eq!(m.items[0].reason, "trash");
    run_account(&svc, USER, &account).await.unwrap();
    assert_eq!(moves(&remote), vec![("[Gmail]/All Mail".to_string(), vec![a], "[Gmail]/Trash".to_string())]);
    assert_eq!(mirror_results(&svc).await, vec![("<a@x>".into(), Some("moved".into())), ("<b@x>".into(), None)]);
    // Usage counts: the mirrored deletion, with its size.
    assert_eq!(e.db.stats().pending(USER, crate::internal_stats::Key::SourceRemoved), 1);
    assert!(e.db.stats().pending(USER, crate::internal_stats::Key::SourceRemovedBytes) > 0);
}

#[tokio::test]
async fn imported_mail_is_never_mirrored() {
    let e = env();
    let remote = FakeRemote::gmail();
    let svc = service(Arc::clone(&e.db), remote.clone(), None);
    let account = add_account(&svc, fields(false, None)).await;
    let account = mirror_level(&svc, account.id, fa::mirror::TRASH, now() - 60).await;
    // Brought by "Import the whole account", and found here by it.
    for (i, (id, result)) in [("<imp@x>", "import"), ("<found@x>", "local")].into_iter().enumerate() {
        let uid = remote.add("[Gmail]/All Mail", Some(id), id, 2, &[]);
        let size = remote.copy_fields("[Gmail]/All Mail", uid).2;
        let (aid, gm) = (account.id, format!("{}", 1000 + i));
        db::pool::with_user_db(&svc.db, USER, move |c| {
            c.execute(
                "INSERT INTO fetch_ledger (account_id, remote_folder, remote_uid, uid_validity, message_key, size, fetched_at, result, gm_msgid, message_id)
                 VALUES (?1, '[Gmail]/All Mail', ?2, 1, ?3, ?4, 0, ?5, ?6, ?3)",
                rusqlite::params![aid, uid, id, size, result, gm],
            )
            .unwrap();
            Ok(())
        })
        .await
        .unwrap();
        let folder = if i == 0 { "INBOX" } else { "Trash" };
        cache_copy(&svc, &remote, "[Gmail]/All Mail", uid, folder, i as u32 + 1, id).await;
    }
    delete_for_good(&svc, "INBOX", 1, now()).await;

    let m = svc.cleanup_now(USER, account.id, None, false).await.unwrap().mirror.unwrap();
    assert_eq!((m.deleted, m.trashed, m.gone, m.different), (0, 0, 0, 0));
    run_account(&svc, USER, &account).await.unwrap();
    assert!(moves(&remote).is_empty());
    assert!(mirror_results(&svc).await.iter().all(|(_, r)| r.is_none()));
}

/// Another message with the Message-ID at the source (a forgery, or not the
/// one deleted here) stays; one already gone needs nothing. Both are settled.
#[tokio::test]
async fn a_message_that_cannot_be_matched_at_the_source_stays_there() {
    let e = env();
    let remote = FakeRemote::gmail();
    let svc = service(Arc::clone(&e.db), remote.clone(), None);
    let account = add_account(&svc, fields(false, None)).await;
    let account = mirror_level(&svc, account.id, fa::mirror::DELETED, now() - 60).await;
    let other = remote.add("[Gmail]/All Mail", Some("<other@x>"), "Other", 2, &[]);
    ledger_row(&svc, &remote, account.id, "[Gmail]/All Mail", other, "<other@x>", "append").await;
    cache_copy(&svc, &remote, "[Gmail]/All Mail", other, "INBOX", 1, "<other@x>").await;
    let gone = remote.add("[Gmail]/All Mail", Some("<gone@x>"), "Gone", 2, &[]);
    ledger_row(&svc, &remote, account.id, "[Gmail]/All Mail", gone, "<gone@x>", "append").await;
    cache_copy(&svc, &remote, "[Gmail]/All Mail", gone, "INBOX", 2, "<gone@x>").await;
    delete_for_good(&svc, "INBOX", 1, now()).await;
    delete_for_good(&svc, "INBOX", 2, now()).await;
    db::pool::with_user_db(&svc.db, USER, |c| {
        c.execute("UPDATE fetch_tombstones SET from_address = 'mallory@example.com' WHERE message_key = '<other@x>'", []).unwrap();
        Ok(())
    })
    .await
    .unwrap();
    remote.state.lock().unwrap().folders.get_mut("[Gmail]/All Mail").unwrap().messages.remove(&gone);

    let m = svc.cleanup_now(USER, account.id, None, false).await.unwrap().mirror.unwrap();
    assert_eq!((m.deleted, m.different, m.gone), (0, 1, 1));
    run_account(&svc, USER, &account).await.unwrap();
    assert!(moves(&remote).is_empty());
    assert_eq!(mirror_results(&svc).await, vec![("<other@x>".into(), Some("different".into())), ("<gone@x>".into(), Some("gone".into()))]);
    assert_eq!(remote.uids("[Gmail]/All Mail"), vec![other]);
}

/// A failed move leaves the deletion for later (the fetch still succeeds),
/// waits before trying again, then goes through.
#[tokio::test]
async fn a_failed_mirror_is_retried_after_a_wait() {
    let e = env();
    let remote = FakeRemote::gmail();
    let svc = service(Arc::clone(&e.db), remote.clone(), None);
    let account = add_account(&svc, fields(false, None)).await;
    let account = mirror_level(&svc, account.id, fa::mirror::DELETED, now() - 60).await;
    let uid = remote.add("[Gmail]/All Mail", Some("<m@x>"), "M", 2, &[]);
    ledger_row(&svc, &remote, account.id, "[Gmail]/All Mail", uid, "<m@x>", "append").await;
    cache_copy(&svc, &remote, "[Gmail]/All Mail", uid, "INBOX", 1, "<m@x>").await;
    delete_for_good(&svc, "INBOX", 1, now()).await;
    remote.state.lock().unwrap().fail_moves = 1;

    run_account(&svc, USER, &account).await.unwrap();
    assert!(moves(&remote).is_empty());
    assert_eq!(mirror_results(&svc).await[0].1, None);
    let selects = |r: &FakeRemote| r.state.lock().unwrap().selects.get("[Gmail]/All Mail").copied().unwrap_or(0);
    let before = selects(&remote);
    run_account(&svc, USER, &account).await.unwrap();
    assert_eq!(selects(&remote), before, "waits before trying again");
    svc.mirror_retry_now(USER, account.id);
    run_account(&svc, USER, &account).await.unwrap();
    assert_eq!(moves(&remote), vec![("[Gmail]/All Mail".to_string(), vec![uid], "[Gmail]/Trash".to_string())]);
    assert_eq!(mirror_results(&svc).await[0].1.as_deref(), Some("moved"));
}

/// Without All Mail the message is moved from the folder it was fetched
/// from; without a trash folder nothing is mirrored (never expunged
/// outright), the account says why, and the deletion waits for a trash.
#[tokio::test]
async fn other_servers_mirror_from_the_fetched_folder() {
    for with_trash in [true, false] {
        let e = env();
        let remote = FakeRemote::new();
        if with_trash {
            remote.folder("Deleted Items", &["\\Trash"]);
        }
        let svc = service(Arc::clone(&e.db), remote.clone(), None);
        let account = add_account(&svc, fields(false, None)).await;
        let account = mirror_level(&svc, account.id, fa::mirror::DELETED, now() - 60).await;
        let uid = remote.add("INBOX", Some("<m@x>"), "M", 2, &[]);
        ledger_row(&svc, &remote, account.id, "INBOX", uid, "<m@x>", "lmtp").await;
        cache_copy(&svc, &remote, "INBOX", uid, "INBOX", 1, "<m@x>").await;
        delete_for_good(&svc, "INBOX", 1, now()).await;
        run_account(&svc, USER, &account).await.unwrap();
        let blocked = svc.load(USER, account.id).await.unwrap().mirror_blocked;
        {
            let s = remote.state.lock().unwrap();
            assert!(s.deletes.is_empty());
            if with_trash {
                assert_eq!(s.moves, vec![("INBOX".to_string(), vec![uid], "Deleted Items".to_string())]);
            } else {
                assert!(s.moves.is_empty());
                assert_eq!(s.folders["INBOX"].messages.len(), 1);
            }
        }
        if with_trash {
            assert_eq!(blocked, None);
            continue;
        }
        assert_eq!(blocked.as_deref(), Some("no_trash"));
        assert_eq!(mirror_results(&svc).await[0].1, None, "waits, unsettled");
        // A trash folder appears: it goes on the next run, and the note clears.
        remote.folder("Trash", &["\\Trash"]);
        let account = svc.load(USER, account.id).await.unwrap();
        run_account(&svc, USER, &account).await.unwrap();
        assert_eq!(moves(&remote), vec![("INBOX".to_string(), vec![uid], "Trash".to_string())]);
        assert_eq!(svc.load(USER, account.id).await.unwrap().mirror_blocked, None);
    }
}

/// #36: with mirroring on, a deletion of today's mail goes on the next run;
/// with it off the age policy alone decides, and today's mail stays.
#[tokio::test]
async fn todays_deletion_goes_only_with_mirroring_and_the_age_policy_still_applies() {
    let e = env();
    let remote = FakeRemote::gmail();
    let svc = service(Arc::clone(&e.db), remote.clone(), None);
    let account = add_account(&svc, AccountFields { cleanup_days: Some(7), ..fields(false, None) }).await;
    let since = now() - 60;
    let today = remote.add("[Gmail]/All Mail", Some("<today@x>"), "Today", 0, &[]);
    ledger_row(&svc, &remote, account.id, "[Gmail]/All Mail", today, "<today@x>", "lmtp").await;
    cache_copy(&svc, &remote, "[Gmail]/All Mail", today, "INBOX", 1, "<today@x>").await;
    let old = remote.add("[Gmail]/All Mail", Some("<old@x>"), "Old", 20, &[]);
    ledger_row(&svc, &remote, account.id, "[Gmail]/All Mail", old, "<old@x>", "lmtp").await;
    cache_copy(&svc, &remote, "[Gmail]/All Mail", old, "INBOX", 2, "<old@x>").await;
    delete_for_good(&svc, "INBOX", 1, now()).await;

    // Off: the fetch leaves today's deletion, cleanup by age takes the old one only.
    run_account(&svc, USER, &account).await.unwrap();
    assert!(moves(&remote).is_empty());
    let p = svc.cleanup_now(USER, account.id, Some(7), true).await.unwrap();
    assert!(p.mirror.is_none());
    assert_eq!(moves(&remote), vec![("[Gmail]/All Mail".to_string(), vec![old], "[Gmail]/Trash".to_string())]);
    assert_eq!(remote.uids("[Gmail]/All Mail"), vec![today]);

    // On: the next run takes today's.
    let account = mirror_level(&svc, account.id, fa::mirror::DELETED, since).await;
    run_account(&svc, USER, &account).await.unwrap();
    assert_eq!(moves(&remote).len(), 2);
    assert_eq!(moves(&remote)[1], ("[Gmail]/All Mail".to_string(), vec![today], "[Gmail]/Trash".to_string()));
    assert!(remote.uids("[Gmail]/All Mail").is_empty());
}

/// #36: a copy that is just missing here (vanished, a wiped cache), or a
/// Message-ID the user deleted here that Rave never fetched, moves nothing.
#[tokio::test]
async fn a_missing_copy_or_a_matching_message_id_alone_moves_nothing() {
    let e = env();
    let remote = FakeRemote::gmail();
    let svc = service(Arc::clone(&e.db), remote.clone(), None);
    let account = add_account(&svc, fields(false, None)).await;
    let account = mirror_level(&svc, account.id, fa::mirror::TRASH, now() - 60).await;
    // Fetched, then gone from the cache without a deletion here.
    let wiped = remote.add("[Gmail]/All Mail", Some("<wiped@x>"), "Wiped", 0, &[]);
    ledger_row(&svc, &remote, account.id, "[Gmail]/All Mail", wiped, "<wiped@x>", "append").await;
    // Fetched, then deleted on the server here by another mail program.
    let vanished = remote.add("[Gmail]/All Mail", Some("<vanished@x>"), "Vanished", 0, &[]);
    ledger_row(&svc, &remote, account.id, "[Gmail]/All Mail", vanished, "<vanished@x>", "append").await;
    cache_copy(&svc, &remote, "[Gmail]/All Mail", vanished, "INBOX", 2, "<vanished@x>").await;
    // Never fetched: the same message reached this mailbox some other way and was deleted for good.
    let other = remote.add("[Gmail]/All Mail", Some("<other@x>"), "Other way", 0, &[]);
    cache_copy(&svc, &remote, "[Gmail]/All Mail", other, "INBOX", 3, "<other@x>").await;
    db::pool::with_user_db(&svc.db, USER, |c| {
        fa::record_vanished(c, "INBOX", &[2], now())?;
        c.execute("DELETE FROM messages WHERE uid = 2", []).unwrap();
        Ok(())
    })
    .await
    .unwrap();
    delete_for_good(&svc, "INBOX", 3, now()).await;

    let m = svc.cleanup_now(USER, account.id, None, false).await.unwrap().mirror.unwrap();
    assert_eq!((m.deleted, m.trashed, m.gone, m.different, m.ambiguous), (0, 0, 0, 0, 0), "{m:?}");
    run_account(&svc, USER, &account).await.unwrap();
    assert!(moves(&remote).is_empty());
    assert!(mirror_results(&svc).await.iter().all(|(_, r)| r.is_none()));
    assert_eq!(remote.uids("[Gmail]/All Mail").len(), 3);
}

/// Put a second message at the source with the same raw text (a copied
/// Message-ID, sender, Date and size); its UID.
fn duplicate(remote: &FakeRemote, folder: &str, uid: u32) -> u32 {
    let mut s = remote.state.lock().unwrap();
    let f = s.folders.get_mut(folder).unwrap();
    let copy = f.messages[&uid].clone();
    let new = f.next_uid;
    f.next_uid += 1;
    f.messages.insert(new, copy);
    new
}

/// #36: a second message with a copied Message-ID stays at the source: the
/// fetched one goes when it can be told apart (its UID, or the copy has
/// another sender); when it cannot, neither goes.
#[tokio::test]
async fn a_second_message_with_a_copied_message_id_stays() {
    // Another server: the UID fetched tells the two apart.
    {
        let e = env();
        let remote = FakeRemote::new();
        remote.folder("Trash", &["\\Trash"]);
        let svc = service(Arc::clone(&e.db), remote.clone(), None);
        let account = add_account(&svc, fields(false, None)).await;
        let account = mirror_level(&svc, account.id, fa::mirror::DELETED, now() - 60).await;
        let real = remote.add("INBOX", Some("<m@x>"), "M", 0, &[]);
        let twin = duplicate(&remote, "INBOX", real);
        ledger_row(&svc, &remote, account.id, "INBOX", real, "<m@x>", "lmtp").await;
        cache_copy(&svc, &remote, "INBOX", real, "INBOX", 1, "<m@x>").await;
        delete_for_good(&svc, "INBOX", 1, now()).await;
        run_account(&svc, USER, &account).await.unwrap();
        assert_eq!(moves(&remote), vec![("INBOX".to_string(), vec![real], "Trash".to_string())]);
        assert_eq!(remote.uids("INBOX"), vec![twin]);
    }
    // Gmail, a forged copy from someone else: only the real one goes.
    {
        let e = env();
        let remote = FakeRemote::gmail();
        let svc = service(Arc::clone(&e.db), remote.clone(), None);
        let account = add_account(&svc, fields(false, None)).await;
        let account = mirror_level(&svc, account.id, fa::mirror::DELETED, now() - 60).await;
        let real = remote.add("[Gmail]/All Mail", Some("<m@x>"), "M", 0, &[]);
        let forged = remote.add_from("[Gmail]/All Mail", "Mallory <mallory@example.com>", "<m@x>", "M", 0);
        ledger_row(&svc, &remote, account.id, "[Gmail]/All Mail", real, "<m@x>", "lmtp").await;
        cache_copy(&svc, &remote, "[Gmail]/All Mail", real, "INBOX", 1, "<m@x>").await;
        delete_for_good(&svc, "INBOX", 1, now()).await;
        run_account(&svc, USER, &account).await.unwrap();
        assert_eq!(moves(&remote), vec![("[Gmail]/All Mail".to_string(), vec![real], "[Gmail]/Trash".to_string())]);
        assert_eq!(remote.uids("[Gmail]/All Mail"), vec![forged]);
    }
    // Gmail, an exact copy in All Mail (the UID fetched was the Inbox's): which
    // one was deleted here is unclear, so both stay, and it is not tried again.
    {
        let e = env();
        let remote = FakeRemote::gmail();
        let svc = service(Arc::clone(&e.db), remote.clone(), None);
        let account = add_account(&svc, fields(false, None)).await;
        let account = mirror_level(&svc, account.id, fa::mirror::DELETED, now() - 60).await;
        let real = remote.add("[Gmail]/All Mail", Some("<m@x>"), "M", 0, &[]);
        duplicate(&remote, "[Gmail]/All Mail", real);
        ledger_row(&svc, &remote, account.id, "[Gmail]/All Mail", real, "<m@x>", "lmtp").await;
        cache_copy(&svc, &remote, "[Gmail]/All Mail", real, "INBOX", 1, "<m@x>").await;
        delete_for_good(&svc, "INBOX", 1, now()).await;
        let m = svc.cleanup_now(USER, account.id, None, false).await.unwrap().mirror.unwrap();
        assert_eq!((m.deleted, m.ambiguous), (0, 1));
        run_account(&svc, USER, &account).await.unwrap();
        assert!(moves(&remote).is_empty());
        assert_eq!(remote.uids("[Gmail]/All Mail").len(), 2);
        assert_eq!(mirror_results(&svc).await, vec![("<m@x>".into(), Some("ambiguous".into()))]);
    }
}

/// #36: the connection drops right after the server moved a message (its
/// answer lost): the next run does not move anything twice. What was moved
/// and recorded is not looked at again; what was moved unrecorded is found
/// gone at the source.
#[tokio::test]
async fn a_retry_after_a_dropped_connection_skips_completed_moves() {
    let e = env();
    let remote = FakeRemote::gmail();
    let svc = service(Arc::clone(&e.db), remote.clone(), None);
    let account = add_account(&svc, fields(false, None)).await;
    let account = mirror_level(&svc, account.id, fa::mirror::DELETED, now() - 60).await;
    // One in All Mail, one fetched from Spam (not in All Mail): two moves.
    let a = remote.add("[Gmail]/All Mail", Some("<a@x>"), "A", 0, &[]);
    ledger_row(&svc, &remote, account.id, "[Gmail]/All Mail", a, "<a@x>", "lmtp").await;
    cache_copy(&svc, &remote, "[Gmail]/All Mail", a, "INBOX", 1, "<a@x>").await;
    let b = remote.add("[Gmail]/Spam", Some("<b@x>"), "B", 0, &[]);
    ledger_row(&svc, &remote, account.id, "[Gmail]/Spam", b, "<b@x>", "append").await;
    cache_copy(&svc, &remote, "[Gmail]/Spam", b, "INBOX", 2, "<b@x>").await;
    db::pool::with_user_db(&svc.db, USER, |c| {
        c.execute("UPDATE fetch_ledger SET remote_folder = '[Gmail]/Spam' WHERE message_key = '<b@x>'", []).unwrap();
        Ok(())
    })
    .await
    .unwrap();
    delete_for_good(&svc, "INBOX", 1, now()).await;
    delete_for_good(&svc, "INBOX", 2, now()).await;
    // The first move is answered, the second is done but its answer lost.
    remote.state.lock().unwrap().drop_after_moves = Some(1);

    run_account(&svc, USER, &account).await.unwrap();
    assert_eq!(moves(&remote).len(), 2);
    assert_eq!(mirror_results(&svc).await, vec![("<a@x>".into(), Some("moved".into())), ("<b@x>".into(), None)]);

    svc.mirror_retry_now(USER, account.id);
    run_account(&svc, USER, &account).await.unwrap();
    assert_eq!(moves(&remote).len(), 2, "nothing moved twice");
    assert_eq!(mirror_results(&svc).await, vec![("<a@x>".into(), Some("moved".into())), ("<b@x>".into(), Some("gone".into()))]);
    assert_eq!(remote.uids("[Gmail]/Trash").len(), 2);
}

/// Save the account's settings as Settings does.
async fn save(svc: &FetchService, id: i64, f: AccountFields) -> fa::FetchAccount {
    db::pool::with_user_db(&svc.db, USER, move |c| fa::update_account(c, id, &f, None, now())).await.unwrap();
    svc.load(USER, id).await.unwrap()
}

/// Mail already in the Trash here when mirroring (or its Trash level) is
/// turned on was not deleted after the user chose it: it is never mirrored,
/// also when the Trash is emptied afterwards (a deletion record dated after
/// `mirror_since`). Mail trashed afterwards is.
#[tokio::test]
async fn mail_in_the_trash_before_mirroring_was_turned_on_stays_at_the_source() {
    let e = env();
    let remote = FakeRemote::gmail();
    let svc = service(Arc::clone(&e.db), remote.clone(), None);
    let account = add_account(&svc, fields(false, None)).await;
    let mut ids = Vec::new();
    for (i, mid) in ["<before@x>", "<emptied@x>", "<after@x>", "<level@x>"].into_iter().enumerate() {
        let uid = remote.add("[Gmail]/All Mail", Some(mid), mid, 2, &[]);
        ledger_row(&svc, &remote, account.id, "[Gmail]/All Mail", uid, mid, "lmtp").await;
        let folder = if i < 2 { "Trash" } else { "INBOX" };
        cache_copy(&svc, &remote, "[Gmail]/All Mail", uid, folder, i as u32 + 1, mid).await;
        ids.push(uid);
    }

    // Turned on (deleted for good only) with two messages in the Trash here.
    let account = save(&svc, account.id, AccountFields { mirror_deletes: Some(fa::mirror::DELETED.into()), ..fields(false, None) }).await;
    // The Trash is emptied: its deletion record is dated after mirror_since.
    db::pool::with_user_db(&svc.db, USER, |c| {
        fa::record_vanished(c, "Trash", &[2], now() + 5)?;
        c.execute("DELETE FROM messages WHERE folder = 'Trash' AND uid = 2", []).unwrap();
        Ok(())
    })
    .await
    .unwrap();
    let m = svc.cleanup_now(USER, account.id, None, false).await.unwrap().mirror.unwrap();
    assert_eq!((m.deleted, m.trashed), (0, 0), "{m:?}");
    run_account(&svc, USER, &account).await.unwrap();
    assert!(moves(&remote).is_empty());

    // Moved to the Trash now, then the Trash level turned on: <after@x>
    // was trashed before the level, so it stays too; <level@x>, trashed
    // once the level is on, goes.
    db::pool::with_user_db(&svc.db, USER, |c| {
        c.execute("UPDATE messages SET folder = 'Trash' WHERE message_id = '<after@x>'", []).unwrap();
        Ok(())
    })
    .await
    .unwrap();
    let account = save(&svc, account.id, AccountFields { mirror_deletes: Some(fa::mirror::TRASH.into()), ..fields(false, None) }).await;
    db::pool::with_user_db(&svc.db, USER, |c| {
        c.execute("UPDATE messages SET folder = 'Trash' WHERE message_id = '<level@x>'", []).unwrap();
        Ok(())
    })
    .await
    .unwrap();
    let m = svc.cleanup_now(USER, account.id, None, false).await.unwrap().mirror.unwrap();
    assert_eq!((m.deleted, m.trashed), (0, 1), "{m:?}");
    run_account(&svc, USER, &account).await.unwrap();
    assert_eq!(moves(&remote), vec![("[Gmail]/All Mail".to_string(), vec![ids[3]], "[Gmail]/Trash".to_string())]);
    assert_eq!(
        mirror_results(&svc).await,
        vec![
            ("<before@x>".into(), Some("trashed_before".into())),
            ("<emptied@x>".into(), Some("trashed_before".into())),
            ("<after@x>".into(), Some("trashed_before".into())),
            ("<level@x>".into(), Some("moved".into())),
        ]
    );
}

/// The account pointed at another server or login: the old ledger rows are
/// settled as stale, and a message with the same Message-ID there (the same
/// fake server here, the worst case) is not touched.
#[tokio::test]
async fn an_account_pointed_elsewhere_mirrors_nothing_of_the_old_one() {
    for change in ["host", "username"] {
        let e = env();
        let remote = FakeRemote::gmail();
        let svc = service(Arc::clone(&e.db), remote.clone(), None);
        let account = add_account(&svc, fields(false, None)).await;
        let account = mirror_level(&svc, account.id, fa::mirror::DELETED, now() - 60).await;
        let uid = remote.add("[Gmail]/All Mail", Some("<m@x>"), "M", 2, &[]);
        ledger_row(&svc, &remote, account.id, "[Gmail]/All Mail", uid, "<m@x>", "lmtp").await;
        cache_copy(&svc, &remote, "[Gmail]/All Mail", uid, "INBOX", 1, "<m@x>").await;
        delete_for_good(&svc, "INBOX", 1, now()).await;
        let aid = account.id;
        db::pool::with_user_db(&svc.db, USER, move |c| fa::set_mirror_blocked(c, aid, Some("no_trash"))).await.unwrap();

        let mut f = AccountFields { mirror_deletes: Some(fa::mirror::DELETED.into()), ..fields(false, None) };
        if change == "host" {
            f.host = "imap.elsewhere.example".into();
        } else {
            f.username = "someone.else@gmail.example".into();
        }
        let account = save(&svc, account.id, f).await;
        assert_eq!(account.mirror_blocked, None, "the old server's note goes");
        let m = svc.cleanup_now(USER, account.id, None, false).await.unwrap().mirror.unwrap();
        assert_eq!((m.deleted, m.gone, m.different), (0, 0, 0));
        run_account(&svc, USER, &account).await.unwrap();
        assert!(moves(&remote).is_empty(), "{change}");
        assert_eq!(remote.uids("[Gmail]/All Mail"), vec![uid]);
        assert_eq!(mirror_results(&svc).await, vec![("<m@x>".into(), Some("stale".into()))]);
    }
}

/// A server that marks no folder `\Trash`: the folder picked as its trash
/// is where mirrored deletions and cleanup by age go (never expunged).
#[tokio::test]
async fn a_picked_trash_folder_is_used_when_the_server_marks_none() {
    let e = env();
    let remote = FakeRemote::new();
    remote.folder("INBOX.Trash", &[]);
    remote.folder("Sent", &["\\Sent"]);
    let svc = service(Arc::clone(&e.db), remote.clone(), None);
    svc.note_session(USER, local_creds());
    let account = add_account(&svc, AccountFields { cleanup_days: Some(7), ..fields(false, None) }).await;
    let account = mirror_level(&svc, account.id, fa::mirror::DELETED, now() - 60).await;
    let young = remote.add("INBOX", Some("<m@x>"), "M", 2, &[]);
    ledger_row(&svc, &remote, account.id, "INBOX", young, "<m@x>", "lmtp").await;
    cache_copy(&svc, &remote, "INBOX", young, "INBOX", 1, "<m@x>").await;
    delete_for_good(&svc, "INBOX", 1, now()).await;
    let old = remote.add("INBOX", Some("<old@x>"), "Old", 20, &[]);
    cache_copy(&svc, &remote, "INBOX", old, "INBOX", 2, "<old@x>").await;

    // Nothing picked: blocked, nothing moved.
    run_account(&svc, USER, &account).await.unwrap();
    assert!(moves(&remote).is_empty());
    assert_eq!(svc.load(USER, account.id).await.unwrap().mirror_blocked.as_deref(), Some("no_trash"));

    // The choices: likely trash folders first; INBOX and Sent are never offered.
    let c = svc.trash_choices(USER, account.id).await.unwrap();
    assert_eq!(c.marked, None);
    assert_eq!(c.folders.iter().map(|f| (f.name.as_str(), f.likely)).collect::<Vec<_>>(), vec![("INBOX.Trash", true)]);
    let refused = svc.pick_trash(USER, account.id, Some("Sent".into())).await.unwrap_err();
    assert_eq!(refused.code, codes::TRASH_NOT_PICKABLE);
    let refused = svc.pick_trash(USER, account.id, Some("Nowhere".into())).await.unwrap_err();
    assert_eq!(refused.code, codes::TRASH_NOT_PICKABLE);

    assert_eq!(svc.pick_trash(USER, account.id, Some("INBOX.Trash".into())).await.unwrap().as_deref(), Some("INBOX.Trash"));
    let account = svc.load(USER, account.id).await.unwrap();
    assert_eq!((account.trash_folder.as_deref(), account.mirror_blocked.as_deref()), (Some("INBOX.Trash"), None));

    run_account(&svc, USER, &account).await.unwrap();
    assert_eq!(moves(&remote), vec![("INBOX".to_string(), vec![young], "INBOX.Trash".to_string())]);
    assert_eq!(mirror_results(&svc).await[0].1.as_deref(), Some("moved"));
    let p = svc.cleanup_now(USER, account.id, Some(7), true).await.unwrap();
    assert_eq!((p.trash.as_deref(), p.blocked, p.moved), (Some("INBOX.Trash"), None, 1));
    assert_eq!(remote.uids("INBOX"), Vec::<u32>::new());
    assert_eq!(remote.uids("INBOX.Trash").len(), 2);
    assert!(remote.state.lock().unwrap().deletes.is_empty(), "only moved, never expunged");
    assert_eq!(svc.trash_choices(USER, account.id).await.unwrap().picked.as_deref(), Some("INBOX.Trash"));
}

/// The picked folder is checked at each run: gone at the source, nothing
/// moves and the account says why; forgetting the pick says no trash again.
#[tokio::test]
async fn a_picked_trash_folder_that_is_gone_blocks_again() {
    let e = env();
    let remote = FakeRemote::new();
    remote.folder("Deleted Messages", &[]);
    let svc = service(Arc::clone(&e.db), remote.clone(), None);
    svc.note_session(USER, local_creds());
    let account = add_account(&svc, AccountFields { cleanup_days: Some(7), ..fields(false, None) }).await;
    let account = mirror_level(&svc, account.id, fa::mirror::DELETED, now() - 60).await;
    svc.pick_trash(USER, account.id, Some("Deleted Messages".into())).await.unwrap();
    remote.state.lock().unwrap().folders.remove("Deleted Messages");

    let uid = remote.add("INBOX", Some("<m@x>"), "M", 20, &[]);
    ledger_row(&svc, &remote, account.id, "INBOX", uid, "<m@x>", "lmtp").await;
    cache_copy(&svc, &remote, "INBOX", uid, "INBOX", 1, "<m@x>").await;
    delete_for_good(&svc, "INBOX", 1, now()).await;
    let account = svc.load(USER, account.id).await.unwrap();
    run_account(&svc, USER, &account).await.unwrap();
    assert!(moves(&remote).is_empty());
    assert_eq!(remote.uids("INBOX"), vec![uid]);
    let account = svc.load(USER, account.id).await.unwrap();
    assert_eq!(account.mirror_blocked.as_deref(), Some("trash_missing"));
    assert_eq!(account.trash_folder.as_deref(), Some("Deleted Messages"), "kept: it may come back");
    assert_eq!(mirror_results(&svc).await[0].1, None, "waits, unsettled");
    let p = svc.cleanup_now(USER, account.id, Some(7), true).await.unwrap();
    assert_eq!((p.trash.as_deref(), p.blocked, p.moved), (None, Some("trash_missing"), 0));
    assert!(!svc.trash_choices(USER, account.id).await.unwrap().picked_present);
    assert!(remote.state.lock().unwrap().deletes.is_empty());

    assert_eq!(svc.pick_trash(USER, account.id, None).await.unwrap(), None);
    let account = svc.load(USER, account.id).await.unwrap();
    assert_eq!((account.trash_folder, account.mirror_blocked.as_deref()), (None, Some("no_trash")));
}

/// A server that starts marking a folder `\Trash` overrides the pick, and
/// no other folder can be picked then.
#[tokio::test]
async fn a_trash_folder_the_server_marks_later_wins_over_the_pick() {
    let e = env();
    let remote = FakeRemote::new();
    remote.folder("Papierkorb", &[]);
    let svc = service(Arc::clone(&e.db), remote.clone(), None);
    svc.note_session(USER, local_creds());
    let account = add_account(&svc, fields(false, None)).await;
    let account = mirror_level(&svc, account.id, fa::mirror::DELETED, now() - 60).await;
    svc.pick_trash(USER, account.id, Some("Papierkorb".into())).await.unwrap();
    remote.folder("Trash", &["\\Trash"]);

    let uid = remote.add("INBOX", Some("<m@x>"), "M", 2, &[]);
    ledger_row(&svc, &remote, account.id, "INBOX", uid, "<m@x>", "lmtp").await;
    cache_copy(&svc, &remote, "INBOX", uid, "INBOX", 1, "<m@x>").await;
    delete_for_good(&svc, "INBOX", 1, now()).await;
    let account = svc.load(USER, account.id).await.unwrap();
    run_account(&svc, USER, &account).await.unwrap();
    assert_eq!(moves(&remote), vec![("INBOX".to_string(), vec![uid], "Trash".to_string())]);
    assert!(remote.uids("Papierkorb").is_empty());
    let c = svc.trash_choices(USER, account.id).await.unwrap();
    assert_eq!(c.marked.as_deref(), Some("Trash"));
    let refused = svc.pick_trash(USER, account.id, Some("Papierkorb".into())).await.unwrap_err();
    assert_eq!((refused.code, refused.detail.as_deref()), (codes::TRASH_NOT_PICKABLE, Some("Trash")));
}

/// Pointing the account at another server or login forgets the pick (the
/// folder belongs to the old one); other changes keep it.
#[tokio::test]
async fn a_repointed_account_forgets_the_picked_trash_folder() {
    for change in ["name", "host", "username"] {
        let e = env();
        let remote = FakeRemote::new();
        remote.folder("Trash", &[]);
        let svc = service(Arc::clone(&e.db), remote.clone(), None);
        let account = add_account(&svc, fields(false, None)).await;
        svc.pick_trash(USER, account.id, Some("Trash".into())).await.unwrap();
        let mut f = fields(false, None);
        match change {
            "name" => f.name = "Work".into(),
            "host" => f.host = "imap.elsewhere.example".into(),
            _ => f.username = "someone.else@gmail.example".into(),
        }
        let account = save(&svc, account.id, f).await;
        let expected = (change == "name").then(|| "Trash".to_string());
        assert_eq!(account.trash_folder, expected, "{change}");
    }
}

// ---------------------------------------------------------------------------
// Empty Trash and Junk automatically (crate::auto_empty, #37): local expiry
// before and after cleanup at the source and deletion mirroring.
// ---------------------------------------------------------------------------

/// The local copy expired from `folder` here by the daily job (its cache
/// step, after the server removed it).
async fn expire_here(svc: &FetchService, kind: crate::auto_empty::Kind, folder: &'static str, uid: u32) {
    db::pool::with_user_db(&svc.db, USER, move |c| crate::auto_empty::forget(c, kind, folder, &[uid], now())).await.unwrap();
}

/// A fetched message 20 days old at the source, its copy here in `folder`.
async fn fetched_copy(svc: &FetchService, remote: &FakeRemote, account_id: i64, folder: &'static str, uid: u32, mid: &'static str) -> u32 {
    let ruid = remote.add("[Gmail]/All Mail", Some(mid), mid, 20, &[]);
    ledger_row(svc, remote, account_id, "[Gmail]/All Mail", ruid, mid, "lmtp").await;
    cache_copy(svc, remote, "[Gmail]/All Mail", ruid, folder, uid, mid).await;
    ruid
}

/// Junk expired here before cleanup at the source: not deliberate, so the
/// original stays; Trash expired here before it: deliberate, so it goes.
#[tokio::test]
async fn local_expiry_before_cleanup_at_the_source_junk_stays_trash_goes() {
    use crate::auto_empty::Kind;
    let e = env();
    let remote = FakeRemote::gmail();
    let svc = service(Arc::clone(&e.db), remote.clone(), None);
    let account = add_account(&svc, AccountFields { cleanup_days: Some(7), ..fields(true, None) }).await;
    let junk = fetched_copy(&svc, &remote, account.id, "Junk", 1, "<junk@x>").await;
    let trash = fetched_copy(&svc, &remote, account.id, "Trash", 1, "<trash@x>").await;
    expire_here(&svc, Kind::Junk, "Junk", 1).await;
    expire_here(&svc, Kind::Trash, "Trash", 1).await;

    let p = svc.cleanup_now(USER, account.id, Some(7), false).await.unwrap();
    assert_eq!(p.by_deleted, 1, "{p:?}");
    assert_eq!(p.kept_examples.iter().find(|k| k.subject == "<junk@x>").map(|k| k.reason), Some("deleted_elsewhere"));
    let p = svc.cleanup_now(USER, account.id, Some(7), true).await.unwrap();
    assert_eq!(p.moved, 1);
    assert_eq!(moves(&remote), vec![("[Gmail]/All Mail".to_string(), vec![trash], "[Gmail]/Trash".to_string())]);
    assert!(remote.uids("[Gmail]/All Mail").contains(&junk), "a false positive keeps its original");
}

/// Cleanup at the source first: the copies here (in Junk too) were present,
/// so both originals went to the source's trash as before; expiring the
/// copies afterwards moves nothing more.
#[tokio::test]
async fn local_expiry_after_cleanup_at_the_source_changes_nothing_there() {
    use crate::auto_empty::Kind;
    let e = env();
    let remote = FakeRemote::gmail();
    let svc = service(Arc::clone(&e.db), remote.clone(), None);
    let account = add_account(&svc, AccountFields { cleanup_days: Some(7), ..fields(true, None) }).await;
    let junk = fetched_copy(&svc, &remote, account.id, "Junk", 1, "<junk@x>").await;
    let trash = fetched_copy(&svc, &remote, account.id, "Trash", 1, "<trash@x>").await;
    let p = svc.cleanup_now(USER, account.id, Some(7), true).await.unwrap();
    assert_eq!(p.moved, 2);
    assert_eq!(moves(&remote), vec![("[Gmail]/All Mail".to_string(), vec![junk, trash], "[Gmail]/Trash".to_string())]);

    expire_here(&svc, Kind::Junk, "Junk", 1).await;
    expire_here(&svc, Kind::Trash, "Trash", 1).await;
    let p = svc.cleanup_now(USER, account.id, Some(7), true).await.unwrap();
    assert_eq!(p.moved, 0);
    run_account(&svc, USER, &account).await.unwrap();
    assert_eq!(moves(&remote).len(), 1);
    assert!(remote.state.lock().unwrap().deletes.is_empty(), "nothing at the source is ever expunged");
}

/// "Delete at the source too": expiring a copy from Junk here is no deletion
/// to mirror; expiring one from the Trash (put there after mirroring was
/// turned on) is, and goes on the next run.
#[tokio::test]
async fn local_expiry_before_mirroring_junk_is_not_mirrored_trash_is() {
    use crate::auto_empty::Kind;
    let e = env();
    let remote = FakeRemote::gmail();
    let svc = service(Arc::clone(&e.db), remote.clone(), None);
    let account = add_account(&svc, fields(true, None)).await;
    let account = mirror_level(&svc, account.id, fa::mirror::DELETED, now() - 60).await;
    let junk = fetched_copy(&svc, &remote, account.id, "Junk", 1, "<junk@x>").await;
    let trash = fetched_copy(&svc, &remote, account.id, "Trash", 1, "<trash@x>").await;
    expire_here(&svc, Kind::Junk, "Junk", 1).await;
    expire_here(&svc, Kind::Trash, "Trash", 1).await;

    let m = svc.cleanup_now(USER, account.id, None, false).await.unwrap().mirror.unwrap();
    assert_eq!((m.deleted, m.trashed), (1, 0), "{m:?}");
    run_account(&svc, USER, &account).await.unwrap();
    assert_eq!(moves(&remote), vec![("[Gmail]/All Mail".to_string(), vec![trash], "[Gmail]/Trash".to_string())]);
    assert!(remote.uids("[Gmail]/All Mail").contains(&junk));
    assert_eq!(mirror_results(&svc).await, vec![("<junk@x>".into(), None), ("<trash@x>".into(), Some("moved".into()))]);
    // Later runs leave the Junk original alone too.
    run_account(&svc, USER, &account).await.unwrap();
    assert_eq!(moves(&remote).len(), 1);
}

/// Mirroring first (Trash level): the copy in the Trash here was mirrored
/// while it was there; expiring it afterwards moves nothing more. The copy
/// in Junk was never a candidate, before or after its expiry.
#[tokio::test]
async fn local_expiry_after_mirroring_moves_nothing_more() {
    use crate::auto_empty::Kind;
    let e = env();
    let remote = FakeRemote::gmail();
    let svc = service(Arc::clone(&e.db), remote.clone(), None);
    let account = add_account(&svc, fields(true, None)).await;
    let account = mirror_level(&svc, account.id, fa::mirror::TRASH, now() - 60).await;
    let junk = fetched_copy(&svc, &remote, account.id, "Junk", 1, "<junk@x>").await;
    let trash = fetched_copy(&svc, &remote, account.id, "Trash", 1, "<trash@x>").await;
    run_account(&svc, USER, &account).await.unwrap();
    assert_eq!(moves(&remote), vec![("[Gmail]/All Mail".to_string(), vec![trash], "[Gmail]/Trash".to_string())]);

    expire_here(&svc, Kind::Junk, "Junk", 1).await;
    expire_here(&svc, Kind::Trash, "Trash", 1).await;
    run_account(&svc, USER, &account).await.unwrap();
    assert_eq!(moves(&remote).len(), 1);
    assert!(remote.uids("[Gmail]/All Mail").contains(&junk));
    assert_eq!(mirror_results(&svc).await, vec![("<junk@x>".into(), None), ("<trash@x>".into(), Some("moved".into()))]);
}

/// The mirroring exclusions hold for expiry from the Trash: mail already in
/// the Trash here when mirroring was turned on stays at the source when it
/// expires later, and imported mail is never mirrored nor cleaned up.
#[tokio::test]
async fn trash_expiry_keeps_the_mirroring_exclusions_and_imported_mail_stays() {
    use crate::auto_empty::Kind;
    let e = env();
    let remote = FakeRemote::gmail();
    let svc = service(Arc::clone(&e.db), remote.clone(), None);
    let account = add_account(&svc, fields(true, None)).await;
    let before = fetched_copy(&svc, &remote, account.id, "Trash", 1, "<before@x>").await;
    // Brought by "Import the whole account", in the Trash here.
    let imported = remote.add("[Gmail]/All Mail", Some("<imp@x>"), "<imp@x>", 20, &[]);
    let size = remote.copy_fields("[Gmail]/All Mail", imported).2;
    let aid = account.id;
    db::pool::with_user_db(&svc.db, USER, move |c| {
        c.execute(
            "INSERT INTO fetch_ledger (account_id, remote_folder, remote_uid, uid_validity, message_key, size, fetched_at, result, gm_msgid, message_id)
             VALUES (?1, '[Gmail]/All Mail', ?2, 1, '<imp@x>', ?3, 0, 'import', '4242', '<imp@x>')",
            rusqlite::params![aid, imported, size],
        )
        .unwrap();
        Ok(())
    })
    .await
    .unwrap();
    cache_copy(&svc, &remote, "[Gmail]/All Mail", imported, "Trash", 2, "<imp@x>").await;

    // Turned on (Trash level) with both already in the Trash here.
    let account = save(&svc, account.id, AccountFields { mirror_deletes: Some(fa::mirror::TRASH.into()), ..fields(true, None) }).await;
    expire_here(&svc, Kind::Trash, "Trash", 1).await;
    expire_here(&svc, Kind::Trash, "Trash", 2).await;
    let m = svc.cleanup_now(USER, account.id, None, false).await.unwrap().mirror.unwrap();
    assert_eq!((m.deleted, m.trashed), (0, 0), "{m:?}");
    run_account(&svc, USER, &account).await.unwrap();
    assert!(moves(&remote).is_empty());
    assert_eq!(remote.uids("[Gmail]/All Mail"), vec![before, imported]);

    // Cleanup by age counts the expired <before@x> as deleted on purpose,
    // but never the imported message (its ledger row is no delivery).
    let p = svc.cleanup_now(USER, account.id, Some(7), false).await.unwrap();
    assert_eq!(p.by_deleted, 1, "{p:?}");
    let kept = p.kept_examples.iter().find(|k| k.subject == "<imp@x>").unwrap();
    assert_eq!((kept.reason, kept.detail.as_deref()), ("not_delivered", Some("import")));
    svc.cleanup_now(USER, account.id, Some(7), true).await.unwrap();
    assert_eq!(moves(&remote), vec![("[Gmail]/All Mail".to_string(), vec![before], "[Gmail]/Trash".to_string())]);
}
