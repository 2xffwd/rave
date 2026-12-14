//! Removing imported mail at the source (#36) against a Gmail-like
//! in-memory server (`fake.rs`), after a real run of the import with the
//! mock IMAP client as the mailbox here.

use std::sync::atomic::AtomicBool;
use std::sync::Arc;
use std::time::Duration;

use super::fake::{service_with, FakeRemote};
use super::import::{self, RunState, SystemClock};
use super::source_cleanup::{self, Outcome};
use super::*;
use crate::db::fetch_accounts::{self as fa, AccountFields};
use crate::db::fetch_import as fi;
use crate::db::import_cleanup::{self as ic, outcome, state};
use crate::db::messages::UpsertMessageParams;
use crate::imap::client::mock::MockImapClient;

const USER: &str = "ab12cd";
const ALL: &str = "[Gmail]/Alla mail";
const TRASH: &str = "[Gmail]/Papperskorgen";

struct Env {
    _tmp: tempfile::TempDir,
    svc: Arc<FetchService>,
    remote: FakeRemote,
    local: Arc<MockImapClient>,
    id: i64,
}

async fn env(remote: FakeRemote) -> Env {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().to_str().unwrap().to_string();
    crate::auth::user_data::provision_user_data(&dir, USER).unwrap();
    let db = Arc::new(db::pool::DbPoolManager::new(dir, 2, Duration::from_secs(600), 10));
    let local = Arc::new(MockImapClient::new());
    let svc = Arc::new(service_with(Arc::clone(&db), remote.clone(), None, local.clone()));
    svc.note_session(
        USER,
        ImapCredentials { host: "mail.here".into(), port: 993, tls: true, email: "anna@here.example".into(), password: "pw".into() },
    );
    let seal = svc.sealer(USER);
    let f = AccountFields {
        name: "Gmail".into(),
        host: "imap.gmail.example".into(),
        port: 993,
        security: "tls".into(),
        username: "anna@gmail.example".into(),
        auth: "password".into(),
        fetch_spam: false,
        enabled: true,
        apply_filters: true,
        cleanup_days: None,
        backfill_days: None,
        local_login: "anna@here.example".into(),
        deliver_folder: None,
        mirror_deletes: None,
    };
    let id = db::pool::with_user_db(&db, USER, move |c| fa::insert_account_sealed(c, &f, |id| seal(id, b"secret"), 1)).await.unwrap();
    Env { _tmp: tmp, svc, remote, local, id }
}

impl Env {
    async fn q<T: Send + 'static>(&self, f: impl FnOnce(&rusqlite::Connection) -> Result<T, String> + Send + 'static) -> T {
        db::pool::with_user_db(&self.svc.db, USER, f).await.unwrap()
    }

    /// Run the whole import, then put what it appended in Rave's cache, as
    /// the sync would (each copy in the folder it went to); the mailbox here
    /// has them too.
    async fn import(&self) {
        let (id, at) = (self.id, now());
        self.q(move |c| fi::start(c, id, at)).await;
        let stop = AtomicBool::new(false);
        let out = import::run_once(&self.svc, USER, self.id, &SystemClock, &mut RunState::default(), &stop).await;
        assert_eq!(out, import::Outcome::Done);
        let appended: Vec<(String, Vec<u8>)> = self.local.appended_dated.lock().unwrap().iter().map(|(f, m, _, _)| (f.clone(), m.clone())).collect();
        for (folder, raw) in &appended {
            let p = mail_parser::MessageParser::default().parse_headers(raw).unwrap();
            let Some(mid) = p.message_id().map(|m| format!("<{m}>")) else { continue };
            let from = matching::sender_address(p.header_raw("From").unwrap_or(""));
            let date = crate::db::messages::parse_date_epoch(p.header_raw("Date").unwrap_or("").trim());
            self.local.add_server_message(folder, header(&mid, &from, date, raw.len() as u32));
        }
        self.q(move |c| {
            for (i, (folder, raw)) in appended.iter().enumerate() {
                let p = mail_parser::MessageParser::default().parse_headers(raw).unwrap();
                let flags = if folder == "Sent" { "\\Sent" } else { "" };
                db::folders::insert_folder_if_new(c, folder, Some("/"), flags)?;
                let mid = p.message_id().map(|m| format!("<{m}>"));
                let from = matching::sender_address(p.header_raw("From").unwrap_or(""));
                let date = crate::db::messages::parse_date_epoch(p.header_raw("Date").unwrap_or("").trim());
                db::messages::upsert_message(
                    c,
                    folder,
                    i as u32 + 1,
                    UpsertMessageParams { message_id: mid.as_deref(), in_reply_to: None, references_header: None, subject: "s", from_address: &from, from_name: "", to_json: "[]", cc_json: "[]", date: "", date_epoch: date, flags_csv: "", size: raw.len() as u32, has_attachments: false, snippet: "", reaction: None },
                )?;
            }
            Ok(())
        })
        .await;
    }

    async fn preview(&self) -> ic::Preview {
        source_cleanup::view(&self.svc, USER, self.id).await.unwrap().preview
    }

    fn folder(p: &ic::Preview, name: &str) -> (u32, u32) {
        p.folders.iter().find(|f| f.folder == name).map(|f| (f.verified, f.skipped)).unwrap_or_default()
    }

    /// Queue a batch as confirming it does, without starting the task.
    async fn queue(&self, folders: &[&str]) -> u32 {
        let id = self.id;
        let folders: Vec<String> = folders.iter().map(|f| f.to_string()).collect();
        self.q(move |c| {
            let token = ic::preview(c, id)?.token;
            ic::start(c, id, &folders, &token, now())
        })
        .await
        .unwrap()
    }

    async fn run(&self) -> Outcome {
        source_cleanup::run_once(&self.svc, USER, self.id, &AtomicBool::new(false), &mut 0).await
    }

    async fn batch(&self) -> ic::Batch {
        let id = self.id;
        self.q(move |c| ic::get(c, id)).await.unwrap()
    }

    fn moves(&self) -> Vec<(String, Vec<u32>, String)> {
        self.remote.state.lock().unwrap().moves.clone()
    }

    /// Each import row's result at the source, by Message-ID.
    async fn results(&self) -> Vec<(Option<String>, Option<String>)> {
        self.q(|c| {
            let mut st = c.prepare("SELECT message_id, mirror_result FROM fetch_ledger WHERE gm_msgid IS NOT NULL ORDER BY remote_uid").unwrap();
            Ok(st.query_map([], |r| Ok((r.get(0)?, r.get(1)?))).unwrap().map(Result::unwrap).collect())
        })
        .await
    }
}

/// The headers of a message on the mailbox here.
fn header(message_id: &str, from: &str, date_epoch: i64, size: u32) -> crate::imap::types::ImapMessageHeader {
    crate::imap::types::ImapMessageHeader {
        uid: 1,
        subject: None,
        from: vec![crate::imap::types::EmailAddress { name: None, address: from.to_string() }],
        to: Vec::new(),
        date: None,
        date_epoch,
        flags: Vec::new(),
        has_attachments: false,
        size,
        message_id: Some(message_id.to_string()),
        in_reply_to: None,
        references: None,
        cc: Vec::new(),
        reaction: None,
        fetched_from: None,
        delivered_to: Vec::new(), arrived: None,
    }
}

/// Inbox, Sent, two archived, one without a Message-ID, a draft, and one that
/// cannot be downloaded (a failed import).
fn mailbox() -> (FakeRemote, [u32; 7]) {
    let r = FakeRemote::gmail_localised();
    let uids = [
        r.add_gmail(ALL, Some("<inbox@example.com>"), "Inbox mail", 30, &[], &["\\Inbox"]),
        r.add_gmail(ALL, Some("<sent@example.com>"), "Sent mail", 29, &[], &["\\Sent"]),
        r.add_gmail(ALL, Some("<arch1@example.com>"), "Archived 1", 28, &[], &[]),
        r.add_gmail(ALL, Some("<arch2@example.com>"), "Archived 2", 27, &[], &[]),
        r.add_gmail(ALL, None, "No Message-ID", 26, &[], &[]),
        r.add_gmail(ALL, Some("<draft@example.com>"), "A draft", 25, &[], &["\\Draft"]),
        r.add_gmail(ALL, Some("<failed@example.com>"), "Unreadable", 24, &[], &[]),
    ];
    r.state.lock().unwrap().bad_body.insert(uids[6]);
    (r, uids)
}

#[tokio::test]
async fn the_preview_counts_by_folder_and_changes_nothing() {
    let (remote, _) = mailbox();
    let e = env(remote).await;
    e.import().await;
    let logins = e.remote.state.lock().unwrap().logins;

    let p = e.preview().await;
    assert_eq!(Env::folder(&p, "INBOX"), (1, 0));
    assert_eq!(Env::folder(&p, "Sent"), (1, 0));
    assert_eq!(Env::folder(&p, "Archive"), (2, 2), "{p:?}");
    assert_eq!((p.verified, p.not_imported, p.no_id, p.ambiguous, p.not_here, p.removed), (4, 2, 1, 0, 0, 0), "{p:?}");
    // Looked at here only: the source is not even connected to.
    assert_eq!(e.remote.state.lock().unwrap().logins, logins);
    assert!(e.moves().is_empty());
    assert!(e.results().await.iter().all(|(_, r)| r.is_none()));
    let id = e.id;
    assert_eq!(e.q(move |c| ic::get(c, id)).await, None, "no batch");
}

#[tokio::test]
async fn a_confirmed_folder_moves_only_its_verified_originals() {
    let (remote, uids) = mailbox();
    let e = env(remote).await;
    e.import().await;
    // Not the preview's token: nothing starts.
    let err = e.svc.source_cleanup_start(USER, e.id, vec!["Archive".into()], "an older preview".into()).await.unwrap_err();
    assert_eq!((err.code, err.detail.as_deref()), (codes::SOURCE_CLEANUP_CHANGED, Some("2")));
    let id = e.id;
    assert_eq!(e.q(move |c| ic::remaining(c, id)).await, 0);
    let token = e.preview().await.token;
    let err = e.svc.source_cleanup_start(USER, e.id, vec!["Nowhere".into()], token.clone()).await.unwrap_err();
    assert_eq!(err.code, codes::SOURCE_CLEANUP_NOTHING);

    assert_eq!(e.svc.source_cleanup_start(USER, e.id, vec!["Archive".into()], token).await.unwrap(), 2);
    for _ in 0..250 {
        if e.batch().await.state != state::RUNNING {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    let b = e.batch().await;
    assert_eq!((b.state.as_str(), b.total, b.moved, b.gone, b.skipped, b.trash.as_deref()), (state::DONE, 2, 2, 0, 0, Some(TRASH)));
    assert_eq!(e.moves(), vec![(ALL.to_string(), vec![uids[2], uids[3]], TRASH.to_string())]);
    // Other folders, the one without an id, the draft and the failed import stay.
    assert_eq!(e.remote.uids(ALL), vec![uids[0], uids[1], uids[4], uids[5], uids[6]]);
    // Usage counts (crate::internal_stats): the import, then the two removed at the source.
    let stats = e.svc.db.stats();
    assert!(stats.pending(USER, crate::internal_stats::Key::MailImported) >= 2);
    assert!(stats.pending(USER, crate::internal_stats::Key::MailImportedBytes) > 0);
    assert_eq!(stats.pending(USER, crate::internal_stats::Key::SourceRemoved), 2);
    assert!(stats.pending(USER, crate::internal_stats::Key::SourceRemovedBytes) > 0);
    let p = e.preview().await;
    assert_eq!((p.removed, p.verified, Env::folder(&p, "Archive")), (2, 2, (0, 2)));
    // The copies here stay.
    let here = e.q(|c| c.query_row("SELECT COUNT(*) FROM messages WHERE folder = 'Archive'", [], |r| r.get::<_, u32>(0)).map_err(|e| e.to_string())).await;
    assert_eq!(here, 3);
}

#[tokio::test]
async fn stopping_a_batch_leaves_the_rest_at_the_source() {
    let (remote, _) = mailbox();
    let e = env(remote).await;
    e.import().await;
    assert_eq!(e.queue(&["INBOX", "Archive"]).await, 3);
    e.svc.source_cleanup_stop(USER, e.id).await.unwrap();
    assert_eq!(e.run().await, Outcome::Stopped);
    assert!(e.moves().is_empty());
    let b = e.batch().await;
    assert_eq!((b.state.as_str(), b.remaining), (state::STOPPED, 0));
    assert_eq!(e.preview().await.verified, 4);
}

/// Right before a move each message is looked at again: changed at the
/// source, its copy here gone, already gone at the source; a second message
/// with a copied Message-ID at the source stays.
#[tokio::test]
async fn each_message_is_checked_again_before_it_moves() {
    let (remote, uids) = mailbox();
    let e = env(remote).await;
    e.import().await;
    assert_eq!(e.queue(&["INBOX", "Sent", "Archive"]).await, 4);
    {
        let mut s = e.remote.state.lock().unwrap();
        let all = s.folders.get_mut(ALL).unwrap();
        // Another size at that UID now.
        all.messages.get_mut(&uids[0]).unwrap().raw.extend_from_slice(&[b'x'; 9000]);
        // Gone at the source (deleted in Gmail).
        all.messages.remove(&uids[2]);
    }
    // The copy here of the sent one is gone.
    e.q(|c| c.execute("DELETE FROM messages WHERE folder = 'Sent'", []).map(|_| ()).map_err(|e| e.to_string())).await;
    // Someone sends a message with archived 2's Message-ID.
    let forged = e.remote.add_from(ALL, "Mallory <mallory@example.com>", "<arch2@example.com>", "Archived 2", 0);

    assert_eq!(e.run().await, Outcome::Done);
    assert_eq!(e.moves(), vec![(ALL.to_string(), vec![uids[3]], TRASH.to_string())]);
    assert!(e.remote.uids(ALL).contains(&forged));
    let results = e.results().await;
    let of = |id: &str| results.iter().find(|(m, _)| m.as_deref() == Some(id)).and_then(|(_, r)| r.clone());
    assert_eq!(of("<inbox@example.com>").as_deref(), Some(outcome::CHANGED));
    assert_eq!(of("<sent@example.com>").as_deref(), Some(outcome::NOT_HERE));
    assert_eq!(of("<arch1@example.com>").as_deref(), Some(outcome::GONE));
    assert_eq!(of("<arch2@example.com>").as_deref(), Some(outcome::MOVED));
    let b = e.batch().await;
    assert_eq!((b.moved, b.gone, b.skipped), (1, 1, 2));
    // The skipped ones stay at the source and can be chosen again later.
    let p = e.preview().await;
    assert_eq!((p.removed, Env::folder(&p, "INBOX"), Env::folder(&p, "Sent")), (2, (1, 0), (0, 1)));
}

#[tokio::test]
async fn a_renumbered_folder_moves_nothing() {
    let (remote, _) = mailbox();
    let e = env(remote).await;
    e.import().await;
    assert_eq!(e.queue(&["Archive"]).await, 2);
    e.remote.renumber(ALL);
    assert_eq!(e.run().await, Outcome::Done);
    assert!(e.moves().is_empty());
    assert_eq!(e.batch().await.skipped, 2);
}

/// The connection drops right after the server moved the second chunk (its
/// answer lost): the next run goes on where it stood and moves nothing twice.
#[tokio::test]
async fn a_batch_cut_off_by_a_dropped_connection_resumes_without_moving_twice() {
    let r = FakeRemote::gmail_localised();
    let n = source_cleanup::CHUNK + 1;
    for i in 0..n {
        r.add_gmail(ALL, Some(&format!("<m{i}@example.com>")), &format!("M{i}"), 10, &[], &[]);
    }
    let e = env(r).await;
    e.import().await;
    assert_eq!(e.queue(&["Archive"]).await, n as u32);
    e.remote.state.lock().unwrap().drop_after_moves = Some(1);

    assert!(matches!(e.run().await, Outcome::Wait(_)));
    assert_eq!(e.moves().len(), 2);
    let b = e.batch().await;
    assert_eq!((b.state.as_str(), b.moved, b.remaining), (state::RUNNING, source_cleanup::CHUNK as u32, 1));
    assert!(b.wait_until.is_some() && b.last_error.is_some());

    assert_eq!(e.run().await, Outcome::Done);
    assert_eq!(e.moves().len(), 2, "nothing moved twice");
    let b = e.batch().await;
    assert_eq!((b.state.as_str(), b.moved, b.gone, b.skipped, b.remaining), (state::DONE, source_cleanup::CHUNK as u32, 1, 0, 0));
    assert!(e.remote.uids(ALL).is_empty());
    assert_eq!(e.remote.uids(TRASH).len(), n);
}

#[tokio::test]
async fn without_a_trash_folder_nothing_is_moved() {
    let (remote, _) = mailbox();
    remote.state.lock().unwrap().folders.remove(TRASH);
    let e = env(remote).await;
    e.import().await;
    e.queue(&["Archive"]).await;
    assert!(matches!(e.run().await, Outcome::Failed(err) if err.code == codes::NO_TRASH));
    assert!(e.moves().is_empty());
    let b = e.batch().await;
    assert_eq!((b.state.as_str(), b.remaining), (state::ERROR, 0));
    assert!(e.remote.state.lock().unwrap().deletes.is_empty());
}

/// A server with neither MOVE nor UIDPLUS: moving would need a plain
/// EXPUNGE, which also removes what another program marked \Deleted. The
/// batch stops before moving anything.
#[tokio::test]
async fn without_move_or_uidplus_nothing_is_moved() {
    let (remote, uids) = mailbox();
    let e = env(remote).await;
    e.import().await;
    e.queue(&["Archive"]).await;
    let marked = e.remote.add_gmail(ALL, Some("<marked@example.com>"), "Marked elsewhere", 1, &["\\Deleted"], &[]);
    e.remote.state.lock().unwrap().capabilities = vec!["IMAP4REV1".into(), "X-GM-EXT-1".into()];
    assert!(matches!(e.run().await, Outcome::Failed(err) if err.code == codes::MOVE_UNSUPPORTED));
    assert!(e.moves().is_empty());
    assert!(e.remote.state.lock().unwrap().deletes.is_empty());
    assert!(e.remote.uids(ALL).contains(&marked) && e.remote.uids(ALL).contains(&uids[2]));
    let b = e.batch().await;
    assert_eq!((b.state.as_str(), b.remaining), (state::ERROR, 0));
    assert!(b.last_error.unwrap().contains("UIDPLUS"));
}

/// With UIDPLUS but no MOVE: COPY, \Deleted and UID EXPUNGE of the chosen
/// messages only; another message marked \Deleted stays.
#[tokio::test]
async fn with_uidplus_only_the_chosen_messages_are_expunged() {
    let (remote, uids) = mailbox();
    let e = env(remote).await;
    e.import().await;
    e.queue(&["Archive"]).await;
    let marked = e.remote.add_gmail(ALL, Some("<marked@example.com>"), "Marked elsewhere", 1, &["\\Deleted"], &[]);
    e.remote.state.lock().unwrap().capabilities = vec!["IMAP4REV1".into(), "X-GM-EXT-1".into(), "UIDPLUS".into()];
    assert_eq!(e.run().await, Outcome::Done);
    assert_eq!(e.remote.state.lock().unwrap().deletes, vec![(ALL.to_string(), vec![uids[2], uids[3]])]);
    assert!(e.remote.uids(ALL).contains(&marked));
    assert_eq!(e.remote.uids(TRASH).len(), 2);
    assert_eq!(e.batch().await.moved, 2);
}

/// Rave's cache still lists the copy here, but the mailbox here no longer
/// has it (a stale cache): the original stays at the source.
#[tokio::test]
async fn a_copy_gone_from_the_mailbox_here_keeps_the_original() {
    let (remote, uids) = mailbox();
    let e = env(remote).await;
    e.import().await;
    e.queue(&["Archive"]).await;
    e.local.remove_server_message("Archive", "<arch1@example.com>");
    assert_eq!(e.run().await, Outcome::Done);
    assert_eq!(e.moves(), vec![(ALL.to_string(), vec![uids[3]], TRASH.to_string())]);
    let results = e.results().await;
    let of = |id: &str| results.iter().find(|(m, _)| m.as_deref() == Some(id)).and_then(|(_, r)| r.clone());
    assert_eq!(of("<arch1@example.com>").as_deref(), Some(outcome::NOT_HERE));
    assert!(e.remote.uids(ALL).contains(&uids[2]));
}

/// Stop pressed while a chunk waits for the account (the fetch holds it):
/// once it gets the account, nothing more is moved.
#[tokio::test]
async fn stop_while_a_chunk_waits_moves_nothing() {
    let (remote, _) = mailbox();
    let e = env(remote).await;
    e.import().await;
    e.queue(&["INBOX", "Archive"]).await;
    let lock = e.svc.account_lock(USER, e.id);
    let held = lock.lock().await;
    let (svc, id) = (Arc::clone(&e.svc), e.id);
    let run = tokio::spawn(async move { source_cleanup::run_once(&svc, USER, id, &AtomicBool::new(false), &mut 0).await });
    // The chunk has been checked at the source and waits for the account.
    for _ in 0..250 {
        if e.remote.state.lock().unwrap().selects.get(ALL).copied().unwrap_or(0) > 0 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    tokio::time::sleep(Duration::from_millis(100)).await;
    e.svc.source_cleanup_stop(USER, e.id).await.unwrap();
    drop(held);
    assert_eq!(run.await.unwrap(), Outcome::Stopped);
    assert!(e.moves().is_empty());
    let b = e.batch().await;
    assert_eq!((b.state.as_str(), b.moved, b.remaining), (state::STOPPED, 0, 0));
    assert_eq!(e.preview().await.verified, 4);
}

/// The account pointed at another login: the batch ends, its rows (Gmail
/// `gm`/`gmuid` keyed import rows) are settled as stale, nothing is moved,
/// and the preview no longer offers them.
#[tokio::test]
async fn an_account_pointed_elsewhere_ends_the_batch_and_moves_nothing() {
    let (remote, _) = mailbox();
    let e = env(remote).await;
    e.import().await;
    assert_eq!(e.queue(&["INBOX", "Archive"]).await, 3);
    let id = e.id;
    let f = AccountFields {
        name: "Gmail".into(),
        host: "imap.gmail.example".into(),
        port: 993,
        security: "tls".into(),
        username: "someone.else@gmail.example".into(),
        auth: "password".into(),
        fetch_spam: false,
        enabled: true,
        apply_filters: true,
        cleanup_days: None,
        backfill_days: None,
        local_login: "anna@here.example".into(),
        deliver_folder: None,
        mirror_deletes: None,
    };
    e.q(move |c| fa::update_account(c, id, &f, None, now())).await;
    assert_eq!(e.run().await, Outcome::Stopped);
    assert!(e.moves().is_empty());
    let b = e.batch().await;
    assert_eq!((b.state.as_str(), b.remaining), (state::ERROR, 0));
    assert!(e.results().await.iter().all(|(_, r)| r.as_deref() == Some("stale")));
    let p = e.preview().await;
    assert_eq!((p.verified, p.removed, p.folders.len()), (0, 0, 0));
}

/// Without a `\Trash` folder imported mail goes to the folder picked as the
/// trash; once that is gone, nothing more is moved.
#[tokio::test]
async fn a_picked_trash_folder_takes_imported_mail_and_its_loss_stops_the_batch() {
    let (remote, _) = mailbox();
    remote.state.lock().unwrap().folders.remove(TRASH);
    remote.folder("[Gmail]/Bin", &[]);
    let e = env(remote).await;
    e.import().await;
    e.svc.pick_trash(USER, e.id, Some("[Gmail]/Bin".into())).await.unwrap();
    e.queue(&["Archive"]).await;
    e.remote.state.lock().unwrap().folders.remove("[Gmail]/Bin");
    assert!(matches!(e.run().await, Outcome::Failed(err) if err.code == codes::TRASH_MISSING));
    assert!(e.moves().is_empty());
    assert!(e.remote.state.lock().unwrap().deletes.is_empty());

    e.remote.folder("[Gmail]/Bin", &[]);
    e.queue(&["Archive"]).await;
    assert_eq!(e.run().await, Outcome::Done);
    assert!(!e.moves().is_empty());
    assert!(e.moves().iter().all(|(_, _, to)| to == "[Gmail]/Bin"));
    assert!(e.remote.state.lock().unwrap().deletes.is_empty());
}
