//! "Import the whole account" from a real Dovecot (#97): the source account
//! and the mailbox here are two users of one Dovecot, reached over plain IMAP
//! on localhost. Run by hand:
//!
//! ```sh
//! docker run -d --name rave-e2e-dovecot -e USER_PASSWORD=secret -p 127.0.0.1:31143:31143 \
//!     -v $PWD/zz-test.conf:/etc/dovecot/conf.d/zz-test.conf:ro dovecot/dovecot:2.4.5
//! RAVE_E2E_DOVECOT=127.0.0.1:31143 cargo test import_imap_e2e -- --ignored
//! ```
//!
//! where `zz-test.conf` allows the plain login and gives the special folders
//! their SPECIAL-USE (as Outlook does, without `\All`):
//!
//! ```text
//! auth_allow_cleartext = yes
//! namespace inbox {
//!   mailbox Sent { special_use = \Sent
//!     auto = create }
//!   mailbox Drafts { special_use = \Drafts
//!     auto = create }
//!   mailbox Junk { special_use = \Junk
//!     auto = create }
//!   mailbox Trash { special_use = \Trash
//!     auto = create }
//! }
//! ```
//!
//! (each `special_use` and `auto` on its own line). Any user logs in with the
//! password `secret` (`USER_PASSWORD`); each run uses new users.

use std::sync::atomic::{AtomicBool, AtomicI64, Ordering};
use std::sync::Arc;
use std::time::Duration;

use super::import::{self, Clock, Outcome, RunState};
use super::remote::{NetPolicy, RealConnector, RemoteConnector, RemoteLogin, Security};
use super::*;
use crate::db::fetch_accounts::{self as fa, AccountFields};
use crate::db::fetch_import::{self as fi, state};
use crate::imap::client::{ImapClient, RealImapClient};

const USER: &str = "e2e0001";

type DbFn = Box<dyn FnOnce(&rusqlite::Connection) -> Result<(), String> + Send>;
const PASSWORD: &str = "secret";

struct TestClock(AtomicI64);

impl Clock for TestClock {
    fn now(&self) -> i64 {
        self.0.load(Ordering::Relaxed)
    }
}

fn server() -> Option<(String, u16)> {
    let addr = std::env::var("RAVE_E2E_DOVECOT").ok()?;
    let (host, port) = addr.rsplit_once(':')?;
    Some((host.to_string(), port.parse().ok()?))
}

fn creds(host: &str, port: u16, user: &str) -> ImapCredentials {
    ImapCredentials { host: host.into(), port, tls: false, email: user.into(), password: PASSWORD.into() }
}

fn client(host: &str) -> RealImapClient {
    RealImapClient::new(Arc::new(crate::mail_transport::MailTransport {
        imap_connector: async_native_tls::TlsConnector::new(),
        imap_connect_host: host.to_string(),
        smtp_connect_host: host.to_string(),
        smtp_tls_params: None,
        imap_host: None,
        smtp_host: None,
    }))
}

fn message(id: Option<&str>, from: &str, subject: &str, days_ago: i64) -> (Vec<u8>, String) {
    // Noon of today, so a message made again later in the run is the same message.
    let noon = chrono::Utc::now().date_naive().and_hms_opt(12, 0, 0).unwrap().and_utc();
    let date = noon - chrono::Duration::days(days_ago);
    let mut raw = format!("From: {from}\r\nTo: alice@example.com\r\nSubject: {subject}\r\nDate: {}\r\n", date.to_rfc2822());
    if let Some(id) = id {
        raw.push_str(&format!("Message-ID: {id}\r\n"));
    }
    raw.push_str(&format!("\r\nHello from {subject}.\r\n"));
    (raw.into_bytes(), super::deliver::imap_internal_date(&date.fixed_offset()))
}

/// Seed a message at the source.
async fn put(c: &RealImapClient, src: &ImapCredentials, folder: &str, id: Option<&str>, subject: &str, days_ago: i64, flags: &[&str]) {
    let (raw, date) = message(id, "Bob <bob@example.com>", subject, days_ago);
    c.append_import(src, folder, &raw, flags, Some(&date)).await.unwrap();
}

/// The subjects in a folder here, with their flags.
async fn here(c: &RealImapClient, creds: &ImapCredentials, folder: &str) -> Vec<(String, Vec<String>)> {
    let flags = c.fetch_uids_and_flags(creds, folder).await.unwrap_or_default();
    let mut out = Vec::new();
    for (uid, f) in flags {
        let headers = c.fetch_headers_basic(creds, folder, &uid.to_string()).await.unwrap();
        out.push((headers[0].subject.clone().unwrap_or_default(), f.into_iter().filter(|f| f != "\\Recent").collect()));
    }
    out.sort();
    out
}

async fn subjects(c: &RealImapClient, creds: &ImapCredentials, folder: &str) -> Vec<String> {
    here(c, creds, folder).await.into_iter().map(|(s, _)| s).collect()
}

/// Run the import until it is done, stopped or waits.
async fn run(svc: &FetchService, id: i64, clock: &TestClock, rs: &mut RunState) -> Outcome {
    import::run_once(svc, USER, id, clock, rs, &AtomicBool::new(false)).await
}

#[tokio::test]
#[ignore = "needs a Dovecot: RAVE_E2E_DOVECOT=127.0.0.1:31143"]
async fn import_imap_e2e_from_a_real_dovecot() {
    let (host, port) = server().expect("RAVE_E2E_DOVECOT=host:port");
    let run_id = uuid::Uuid::new_v4().simple().to_string()[..8].to_string();
    let (src_user, here_user) = (format!("src{run_id}@example.com"), format!("here{run_id}@example.com"));
    let (src, mine) = (creds(&host, port, &src_user), creds(&host, port, &here_user));
    let c = client(&host);

    // The source: an inbox (two recent, one old, one without a Message-ID),
    // Sent, Drafts, Junk, Trash, nested and non-ASCII folders, a keyword.
    for f in ["Work", "Work/Clients", "R&AOQ-kningar", "Projekt/&AMk-t&AOk-"] {
        c.create_folder(&src, f).await.unwrap();
    }
    put(&c, &src, "INBOX", Some("<recent1@e2e.example>"), "Recent one", 1, &[]).await;
    put(&c, &src, "INBOX", Some("<recent2@e2e.example>"), "Recent two", 2, &["\\Seen"]).await;
    put(&c, &src, "INBOX", Some("<old@e2e.example>"), "Old inbox", 200, &["\\Seen", "$label2"]).await;
    put(&c, &src, "INBOX", None, "Old without id", 300, &[]).await;
    put(&c, &src, "Sent", Some("<sent@e2e.example>"), "Sent by me", 100, &["\\Seen"]).await;
    put(&c, &src, "Drafts", Some("<draft@e2e.example>"), "Unfinished", 3, &["\\Draft"]).await;
    put(&c, &src, "Junk", Some("<junk@e2e.example>"), "Spammy", 4, &[]).await;
    put(&c, &src, "Trash", Some("<trash@e2e.example>"), "Thrown away", 50, &["\\Seen"]).await;
    put(&c, &src, "Work", Some("<work@e2e.example>"), "Work thing", 60, &["\\Flagged", "\\Answered"]).await;
    for i in 0..4 {
        put(&c, &src, "Work/Clients", Some(&format!("<client{i}@e2e.example>")), &format!("Client {i}"), 70 + i, &[]).await;
    }
    put(&c, &src, "R&AOQ-kningar", Some("<bill@e2e.example>"), "Elräkning", 80, &["\\Seen"]).await;
    put(&c, &src, "Projekt/&AMk-t&AOk-", Some("<summer@e2e.example>"), "Summer project", 90, &[]).await;

    // Rave, with the source as another account (plain IMAP on localhost).
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().to_str().unwrap().to_string();
    crate::auth::user_data::provision_user_data(&dir, USER).unwrap();
    let db = Arc::new(db::pool::DbPoolManager::new(dir, 2, Duration::from_secs(600), 10));
    let connector = RealConnector {
        policy: NetPolicy { allowed_ports: vec![port], allow_private: true, allow_plain: true, extra_ca: None },
        max_literal: 51 << 20,
    };
    let local: Arc<dyn ImapClient> = Arc::new(client(&host));
    let mut svc = FetchService::new(&[7u8; 32], Arc::clone(&db), Arc::new(connector), Arc::clone(&local), None, true);
    svc.note_session(USER, mine.clone());
    let fields = AccountFields {
        name: "Old provider".into(),
        host: host.clone(),
        port,
        security: "plain".into(),
        username: src_user.clone(),
        auth: "password".into(),
        fetch_spam: false,
        enabled: true,
        apply_filters: false,
        cleanup_days: None,
        // The inbox's last few days, fetched first.
        backfill_days: Some(5),
        local_login: here_user.clone(),
        deliver_folder: None,
        mirror_deletes: None,
    };
    let seal = svc.sealer(USER);
    let id = db::pool::with_user_db(&db, USER, move |c| fa::insert_account_sealed(c, &fields, |id| seal(id, PASSWORD.as_bytes()), 1)).await.unwrap();
    let q = |f: DbFn| {
        let db = Arc::clone(&db);
        async move { db::pool::with_user_db(&db, USER, f).await.unwrap() }
    };

    // The backfill takes the inbox's recent two.
    let report = svc.fetch_now(USER, id).await.unwrap();
    assert_eq!(report.fetched, 2, "{report:?}");
    assert_eq!(subjects(&c, &mine, "INBOX").await, vec!["Recent one", "Recent two"]);

    // The estimate lists every folder with its count; Trash and Junk unticked.
    let est = import::estimate(&svc, USER, id).await.unwrap();
    assert_eq!(est.kind, "folders");
    let listed: Vec<(String, Option<u32>, bool)> = est.folders.iter().map(|f| (f.display.clone(), f.messages, f.chosen)).collect();
    for want in [
        ("INBOX", Some(4), true),
        ("Sent", Some(1), true),
        ("Work/Clients", Some(4), true),
        ("Räkningar", Some(1), true),
        ("Projekt/Été", Some(1), true),
        ("Junk", Some(1), false),
        ("Trash", Some(1), false),
        ("Drafts", Some(1), false),
    ] {
        assert!(listed.contains(&(want.0.to_string(), want.1, want.2)), "{want:?} in {listed:?}");
    }

    // Start with Trash ticked, and a small budget: it waits for the day.
    let now = chrono::Utc::now().timestamp();
    q(Box::new(move |c| {
        fi::set_kind(c, id, Some(&fi::FolderChoices { folders: vec![("Trash".to_string(), true)], prefix: None }), now)?;
        fi::start(c, id, now)
    }))
    .await;
    let clock = TestClock(AtomicI64::new(now));
    // Room for what the backfill downloaded and one more message.
    let used: u64 = {
        let db = Arc::clone(&db);
        db::pool::with_user_db(&db, USER, move |c| fi::bytes_log(c, id, 0)).await.unwrap().iter().map(|(_, b)| b).sum()
    };
    svc.import_daily_bytes = used + message(None, "Bob <bob@example.com>", "Old without id", 300).0.len() as u64 + 20;
    let mut rs = RunState::default();
    let Outcome::Wait { reason, until } = run(&svc, id, &clock, &mut rs).await else { panic!("waits for the budget") };
    assert_eq!(reason, "budget");
    assert_eq!(subjects(&c, &mine, "INBOX").await, vec!["Old without id", "Recent one", "Recent two"], "one more, the newest first");

    // A crash between the claim and the result: the next message of Work was
    // claimed and stored here, but its result never written.
    let work = local.folder_status(&src, "Work").await.unwrap();
    let key = import_imap::ledger_key(None, "Work", work.uid_validity, 1);
    {
        let k = key.clone();
        q(Box::new(move |c| {
            fi::begin(
                c,
                &fi::ImportEntry {
                    account_id: id,
                    remote_folder: "Work".into(),
                    remote_uid: 1,
                    uid_validity: work.uid_validity,
                    key: k,
                    gm_msgid: None,
                    message_id: Some("<work@e2e.example>".into()),
                    size: 1,
                    at: now,
                    result: "pending".into(),
                    local_folder: Some("Work".into()),
                    local_uid: None,
                },
            )
            .map(|_| ())
        }))
        .await;
        let (raw, date) = message(Some("<work@e2e.example>"), "Bob <bob@example.com>", "Work thing", 60);
        let mut stored = format!("{}: {}\r\n", import_imap::IMPORT_ID_HEADER, svc.import_id(USER, id, &key)).into_bytes();
        stored.extend(raw);
        // Made by the first run already.
        let _ = c.create_folder(&mine, "Work").await;
        c.append_import(&mine, "Work", &stored, &["\\Flagged"], Some(&date)).await.unwrap();
    }

    // The next day, after a restart, with room: resumes where it stood.
    clock.0.store(until + 1, Ordering::Relaxed);
    svc.import_daily_bytes = import::DEFAULT_DAILY_BYTES;
    assert_eq!(run(&svc, id, &clock, &mut RunState::default()).await, Outcome::Done);

    assert_eq!(subjects(&c, &mine, "INBOX").await, vec!["Old inbox", "Old without id", "Recent one", "Recent two"], "the backfill's two not again");
    let inbox = here(&c, &mine, "INBOX").await;
    let old = inbox.iter().find(|(s, _)| s == "Old inbox").unwrap();
    assert!(old.1.contains(&"\\Seen".to_string()) && old.1.contains(&"$label2".to_string()), "{old:?}");
    assert_eq!(subjects(&c, &mine, "Sent").await, vec!["Sent by me"]);
    assert_eq!(subjects(&c, &mine, "Work").await, vec!["Work thing"], "the one stored before the crash not again");
    assert_eq!(subjects(&c, &mine, "Work/Clients").await, vec!["Client 0", "Client 1", "Client 2", "Client 3"]);
    assert_eq!(subjects(&c, &mine, "R&AOQ-kningar").await, vec!["Elräkning"]);
    assert_eq!(subjects(&c, &mine, "Projekt/&AMk-t&AOk-").await, vec!["Summer project"]);
    assert_eq!(subjects(&c, &mine, "Trash").await, vec!["Thrown away"], "Trash when ticked");
    assert!(subjects(&c, &mine, "Junk").await.is_empty(), "Junk not ticked");
    assert!(subjects(&c, &mine, "Drafts").await.is_empty(), "drafts never");
    let counts = {
        let db = Arc::clone(&db);
        db::pool::with_user_db(&db, USER, move |c| fi::counts(c, id)).await.unwrap()
    };
    assert_eq!((counts.imported, counts.already_here, counts.drafts, counts.failed), (11, 2, 1, 0), "{counts:?}");

    // Nothing changed at the source: still there, still unread where it was.
    assert_eq!(subjects(&c, &src, "INBOX").await.len(), 4);
    assert!(here(&c, &src, "Work/Clients").await.iter().all(|(_, f)| f.is_empty()), "read with BODY.PEEK");

    // Work/Clients renumbered at the source (made again: a new UIDVALIDITY),
    // with one new message: only that one comes.
    // (A new client: a cached session with the folder selected fails once it is renamed.)
    let before = client(&host).folder_status(&src, "Work/Clients").await.unwrap().uid_validity;
    client(&host).rename_folder(&src, "Work/Clients", "Work/Old").await.unwrap();
    let c2 = client(&host);
    c2.create_folder(&src, "Work/Clients").await.unwrap();
    for i in 0..4 {
        put(&c2, &src, "Work/Clients", Some(&format!("<client{i}@e2e.example>")), &format!("Client {i}"), 70 + i, &[]).await;
    }
    put(&c2, &src, "Work/Clients", Some("<client-new@e2e.example>"), "Client new", 0, &[]).await;
    client(&host).delete_folder(&src, "Work/Old").await.unwrap();
    assert_ne!(client(&host).folder_status(&src, "Work/Clients").await.unwrap().uid_validity, before);
    q(Box::new(move |c| fi::start(c, id, now))).await;
    assert_eq!(run(&svc, id, &clock, &mut RunState::default()).await, Outcome::Done);
    assert_eq!(subjects(&c, &mine, "Work/Clients").await, vec!["Client 0", "Client 1", "Client 2", "Client 3", "Client new"]);
    let job = {
        let db = Arc::clone(&db);
        db::pool::with_user_db(&db, USER, move |c| fi::get_job(c, id)).await.unwrap().unwrap()
    };
    assert_eq!(job.state, state::DONE);

    // The ongoing fetch does not bring the imported inbox mail again.
    let report = svc.fetch_now(USER, id).await.unwrap();
    assert_eq!(report.fetched, 0);
    assert_eq!(subjects(&c, &mine, "INBOX").await.len(), 4);
}

/// The source must be reachable through the real connector (sanity check of the setup).
#[tokio::test]
#[ignore = "needs a Dovecot: RAVE_E2E_DOVECOT=127.0.0.1:31143"]
async fn import_imap_e2e_lists_special_use() {
    let (host, port) = server().expect("RAVE_E2E_DOVECOT=host:port");
    let connector = RealConnector {
        policy: NetPolicy { allowed_ports: vec![port], allow_private: true, allow_plain: true, extra_ca: None },
        max_literal: 1 << 20,
    };
    let login = RemoteLogin { host, port, security: Security::Plain, username: "lister@example.com".into(), password: PASSWORD.into(), xoauth2: false };
    let mut s = connector.connect(&login).await.unwrap();
    let folders = s.list_folders().await.unwrap();
    s.logout().await;
    let sent = folders.iter().find(|f| f.name == "Sent").unwrap();
    assert!(sent.has("\\Sent"));
    assert_eq!(sent.delimiter.as_deref(), Some("/"));
    assert!(!folders.iter().any(|f| f.has("\\All")), "no \\All, as on Outlook");
}
