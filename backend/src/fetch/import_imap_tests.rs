//! "Import the whole account" from an IMAP server other than Gmail (#97),
//! against the in-memory server (`fake.rs`) with SPECIAL-USE folders and the
//! mock IMAP client as the mailbox here. The same against a real Dovecot:
//! `import_imap_e2e`.

use std::sync::atomic::{AtomicBool, AtomicI64, Ordering};
use std::sync::Arc;
use std::time::Duration;

use super::fake::{service_with, FakeRemote};
use super::import::{self, Clock, Outcome, RunState};
use super::*;
use crate::db::fetch_accounts::{self as fa, AccountFields};
use crate::db::fetch_import::{self as fi, state};
use crate::imap::client::mock::MockImapClient;

const USER: &str = "ab12cd";

struct FakeClock(AtomicI64);

impl Clock for FakeClock {
    fn now(&self) -> i64 {
        self.0.load(Ordering::Relaxed)
    }
}

impl FakeClock {
    fn advance(&self, secs: i64) {
        self.0.fetch_add(secs, Ordering::Relaxed);
    }
}

struct Env {
    _tmp: tempfile::TempDir,
    svc: FetchService,
    remote: FakeRemote,
    local: Arc<MockImapClient>,
    id: i64,
    clock: FakeClock,
    stop: AtomicBool,
}

fn fields() -> AccountFields {
    AccountFields {
        name: "Work".into(),
        host: "mail.example.com".into(),
        port: 993,
        security: "tls".into(),
        username: "alice@example.com".into(),
        auth: "password".into(),
        fetch_spam: false,
        enabled: true,
        apply_filters: true,
        cleanup_days: None,
        backfill_days: None,
        local_login: "alice@here.example".into(),
        deliver_folder: None,
        mirror_deletes: None,
    }
}

async fn env_with(remote: FakeRemote, local: MockImapClient) -> Env {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().to_str().unwrap().to_string();
    crate::auth::user_data::provision_user_data(&dir, USER).unwrap();
    let db = Arc::new(db::pool::DbPoolManager::new(dir, 2, Duration::from_secs(600), 10));
    let local = Arc::new(local);
    let svc = service_with(Arc::clone(&db), remote.clone(), None, local.clone());
    svc.note_session(
        USER,
        ImapCredentials { host: "mail.here".into(), port: 993, tls: true, email: "alice@here.example".into(), password: "pw".into() },
    );
    let seal = svc.sealer(USER);
    let f = fields();
    let id = db::pool::with_user_db(&db, USER, move |c| fa::insert_account_sealed(c, &f, |id| seal(id, b"secret"), 1)).await.unwrap();
    Env { _tmp: tmp, svc, remote, local, id, clock: FakeClock(AtomicI64::new(1_800_000_000)), stop: AtomicBool::new(false) }
}

async fn env(remote: FakeRemote) -> Env {
    env_with(remote, MockImapClient::new()).await
}

impl Env {
    async fn q<T: Send + 'static>(&self, f: impl FnOnce(&rusqlite::Connection) -> Result<T, String> + Send + 'static) -> T {
        db::pool::with_user_db(&self.svc.db, USER, f).await.unwrap()
    }

    /// Start a folders import with these choices (folder, chosen).
    async fn start_with(&self, choices: &[(&str, bool)], prefix: Option<&str>) {
        let (id, now) = (self.id, self.clock.now());
        let choices = fi::FolderChoices { folders: choices.iter().map(|(f, c)| (f.to_string(), *c)).collect(), prefix: prefix.map(str::to_string) };
        self.q(move |c| {
            fi::set_kind(c, id, Some(&choices), now)?;
            fi::start(c, id, now)
        })
        .await;
    }

    async fn start(&self) {
        self.start_with(&[], None).await;
    }

    /// Start again (resume, or run again after done) as it was.
    async fn resume(&self) {
        let (id, now) = (self.id, self.clock.now());
        self.q(move |c| fi::start(c, id, now)).await;
    }

    async fn run(&self, rs: &mut RunState) -> Outcome {
        import::run_once(&self.svc, USER, self.id, &self.clock, rs, &self.stop).await
    }

    async fn counts(&self) -> fi::Counts {
        let id = self.id;
        self.q(move |c| fi::counts(c, id)).await
    }

    async fn job(&self) -> fi::ImportJob {
        let id = self.id;
        self.q(move |c| fi::get_job(c, id)).await.unwrap()
    }

    /// What was appended here: (folder, message as text, flags).
    fn appended(&self) -> Vec<(String, String, Vec<String>)> {
        self.local.appended_dated.lock().unwrap().iter().map(|(f, m, fl, _)| (f.clone(), String::from_utf8_lossy(m).into_owned(), fl.clone())).collect()
    }

    fn appended_subject(&self, subject: &str) -> Vec<(String, String, Vec<String>)> {
        self.appended().into_iter().filter(|(_, m, _)| m.contains(&format!("Subject: {subject}\r\n"))).collect()
    }

    fn folder_of(&self, subject: &str) -> Option<String> {
        let found = self.appended_subject(subject);
        assert!(found.len() <= 1, "{subject} imported {} times", found.len());
        found.into_iter().next().map(|(f, _, _)| f)
    }
}

/// A Dovecot-like account: SPECIAL-USE, nested and non-ASCII folders, a
/// virtual \All folder, Drafts, Junk and Trash.
fn mailbox() -> FakeRemote {
    let r = FakeRemote::new();
    for (name, attrs) in [
        ("Sent", &["\\Sent"][..]),
        ("Drafts", &["\\Drafts"]),
        ("Junk", &["\\Junk"]),
        ("Trash", &["\\Trash"]),
        ("Work", &[]),
        ("Work/Clients", &[]),
        ("R&AOQ-kningar", &[]),
        ("Virtual/All", &["\\All"]),
    ] {
        r.folder(name, attrs);
    }
    r.add("INBOX", Some("<inbox@x.example>"), "Inbox mail", 30, &["\\Seen", "$label2", "$Forwarded"]);
    r.add("INBOX", None, "No Message-ID", 29, &[]);
    r.add("Sent", Some("<sent@x.example>"), "Sent mail", 28, &["\\Seen"]);
    r.add("Drafts", Some("<draft@x.example>"), "A draft", 27, &["\\Draft"]);
    r.add("Junk", Some("<junk@x.example>"), "Junk mail", 26, &[]);
    r.add("Trash", Some("<trash@x.example>"), "Thrown away", 25, &["\\Seen"]);
    r.add("Work", Some("<work@x.example>"), "Work mail", 24, &["\\Flagged", "\\Answered"]);
    r.add("Work/Clients", Some("<client@x.example>"), "Client mail", 23, &[]);
    r.add("R&AOQ-kningar", Some("<bill@x.example>"), "A bill", 22, &["\\Seen"]);
    r.add("Virtual/All", Some("<inbox@x.example>"), "Inbox mail", 30, &[]);
    r
}

#[tokio::test]
async fn every_folder_is_imported_once_where_it_belongs() {
    let e = env(mailbox()).await;
    e.start().await;
    let mut rs = RunState::default();
    assert_eq!(e.run(&mut rs).await, Outcome::Done);

    assert_eq!(e.folder_of("Inbox mail").as_deref(), Some("INBOX"), "once, not again from the virtual folder");
    assert_eq!(e.folder_of("No Message-ID").as_deref(), Some("INBOX"));
    assert_eq!(e.folder_of("Sent mail").as_deref(), Some("Sent"));
    assert_eq!(e.folder_of("Work mail").as_deref(), Some("Work"));
    assert_eq!(e.folder_of("Client mail").as_deref(), Some("Work/Clients"));
    assert_eq!(e.folder_of("A bill").as_deref(), Some("R&AOQ-kningar"));
    assert_eq!(e.folder_of("A draft"), None, "drafts are not imported");
    assert_eq!(e.folder_of("Junk mail"), None, "Junk only when ticked");
    assert_eq!(e.folder_of("Thrown away"), None, "Trash only when ticked");
    assert_eq!(e.appended().len(), 6);
    // Usage counts (crate::internal_stats): each message imported, and its size.
    assert_eq!(e.svc.db.stats().pending(USER, crate::internal_stats::Key::MailImported), 6);
    assert!(e.svc.db.stats().pending(USER, crate::internal_stats::Key::MailImportedBytes) > 0);
    let created = e.local.created_folders.lock().unwrap().clone();
    for f in ["Sent", "Work", "Work/Clients", "R&AOQ-kningar"] {
        assert!(created.contains(&f.to_string()), "{f} made here: {created:?}");
    }
    assert!(!created.iter().any(|f| f == "Junk" || f == "Trash" || f == "Drafts"));

    // Flags, keywords as tags, where it came from, and the arrival time.
    let (_, inbox, flags) = e.appended_subject("Inbox mail").remove(0);
    assert_eq!(flags, vec!["\\Seen".to_string(), "$label2".to_string()]);
    assert!(inbox.starts_with("X-Rave-Fetched-From: Work\r\nX-Rave-Import-Id: "), "{inbox}");
    assert_eq!(e.appended_subject("Work mail")[0].2, vec!["\\Flagged".to_string(), "\\Answered".to_string()]);
    assert!(e.local.appended_dated.lock().unwrap().iter().all(|(_, _, _, d)| d.as_deref().is_some_and(|d| d.starts_with('"'))));

    let c = e.counts().await;
    assert_eq!((c.processed, c.imported, c.drafts, c.failed, c.already_here), (7, 6, 1, 0, 0));
    let job = e.job().await;
    assert_eq!((job.state.as_str(), job.total_estimate, job.tags_ok), (state::DONE, Some(7), Some(true)));
    // Nothing changed at the source; it was only read.
    {
        let s = e.remote.state.lock().unwrap();
        assert!(s.moves.is_empty() && s.deletes.is_empty());
        assert_eq!(s.folders["INBOX"].messages[&1].flags, vec!["\\Seen", "$label2", "$Forwarded"]);
    }
    // Imported mail is quiet.
    e.q(|c| {
        assert!(fi::is_quiet(c, "Work", 9999, Some("<work@x.example>")));
        Ok(())
    })
    .await;

    // Run again: nothing is downloaded or imported twice.
    e.resume().await;
    let downloads = e.remote.state.lock().unwrap().downloads.len();
    assert_eq!(e.run(&mut rs).await, Outcome::Done);
    assert_eq!(e.appended().len(), 6);
    assert_eq!(e.remote.state.lock().unwrap().downloads.len(), downloads);
    // Imports are not "not delivered" and never mirrored or cleaned up as fetched mail.
    let id = e.id;
    assert_eq!(e.q(move |c| Ok(fa::not_delivered(c, id))).await.0, 0);
    assert_eq!(e.q(move |c| fi::imported_ids(c, &["<work@x.example>".to_string()])).await.len(), 1);
}

/// Trash and Junk come when ticked; a folder unticked stays out; a prefix
/// puts the source's own folders under one folder here.
#[tokio::test]
async fn trash_and_junk_when_chosen_and_a_prefix() {
    let e = env(mailbox()).await;
    e.start_with(&[("Trash", true), ("Junk", true), ("Work/Clients", false)], Some("Old account")).await;
    assert_eq!(e.run(&mut RunState::default()).await, Outcome::Done);
    assert_eq!(e.folder_of("Thrown away").as_deref(), Some("Trash"));
    assert_eq!(e.folder_of("Junk mail").as_deref(), Some("Junk"));
    assert_eq!(e.folder_of("Client mail"), None);
    assert_eq!(e.folder_of("Work mail").as_deref(), Some("Old account/Work"));
    assert_eq!(e.folder_of("A bill").as_deref(), Some("Old account/R&AOQ-kningar"));
    assert_eq!(e.folder_of("Sent mail").as_deref(), Some("Sent"), "special folders are not under the prefix");
    assert_eq!(e.folder_of("Inbox mail").as_deref(), Some("INBOX"));
}

/// What the ongoing fetch (or the inbox's "last few days") delivered, a copy
/// here, and mail deleted here on purpose are not imported.
#[tokio::test]
async fn nothing_twice_with_the_backfill_copies_and_deletions() {
    let r = FakeRemote::new();
    let backfilled = r.add("INBOX", Some("<backfill@x.example>"), "Backfilled", 2, &[]);
    let no_id = r.add("INBOX", None, "Backfilled without an id", 1, &[]);
    r.add("INBOX", Some("<old@x.example>"), "Old", 100, &[]);
    r.folder("Projects", &[]);
    let copy = r.add("Projects", Some("<copy@x.example>"), "Copy here", 50, &[]);
    let deleted = r.add("Projects", Some("<deleted@x.example>"), "Deleted here", 60, &[]);
    let e = env(r.clone()).await;
    let (from, date, size) = r.copy_fields("Projects", copy);
    let (dfrom, ddate, dsize) = r.copy_fields("Projects", deleted);
    let id = e.id;
    e.q(move |c| {
        // The inbox's backfill took two (one has no Message-ID: its hash key).
        for (uid, key) in [(backfilled, "<backfill@x.example>".to_string()), (no_id, "hash:abc".to_string())] {
            c.execute(
                "INSERT INTO fetch_ledger (account_id, remote_folder, remote_uid, uid_validity, message_key, size, fetched_at, result) VALUES (?1, 'INBOX', ?2, 1, ?3, 1, 1, 'lmtp')",
                rusqlite::params![id, uid, key],
            )
            .map_err(|e| e.to_string())?;
        }
        c.execute(
            "INSERT INTO fetch_tombstones (message_key, folder, from_address, date_epoch, size, origin, deleted_at) VALUES ('<deleted@x.example>', 'Projects', ?1, ?2, ?3, 'user', 1)",
            rusqlite::params![dfrom, ddate, dsize],
        )
        .map_err(|e| e.to_string())?;
        db::folders::upsert_folder(c, db::folders::UpsertFolderParams { name: "Archive", delimiter: Some("/"), parent: None, flags_csv: "\\Archive", is_subscribed: true, total_count: 1, unread_count: 0, uid_validity: 1, highest_modseq: 0 })?;
        db::messages::upsert_message(c, "Archive", 5, db::messages::UpsertMessageParams { message_id: Some("<copy@x.example>"), in_reply_to: None, references_header: None, subject: "Copy here", from_address: &from, from_name: "", to_json: "[]", cc_json: "[]", date: "", date_epoch: date, flags_csv: "", size, has_attachments: false, snippet: "", reaction: None })
    })
    .await;
    e.start().await;
    assert_eq!(e.run(&mut RunState::default()).await, Outcome::Done);
    assert_eq!(e.appended().len(), 1);
    assert_eq!(e.folder_of("Old").as_deref(), Some("INBOX"));
    let c = e.counts().await;
    assert_eq!((c.imported, c.already_here, c.deleted_here), (1, 3, 1));
}

/// A message filed in two folders (a server with labels): into both here,
/// unless the server says they are one (OBJECTID), then once.
#[tokio::test]
async fn a_message_in_two_folders_without_and_with_objectid() {
    let make = || {
        let r = FakeRemote::new();
        r.folder("Clients", &[]);
        r.folder("Invoices", &[]);
        let uid = r.add("Clients", Some("<both@x.example>"), "In two folders", 5, &[]);
        let other = r.file_also("Clients", uid, "Invoices");
        (r, uid, other)
    };
    let (r, _, _) = make();
    let e = env(r).await;
    e.start().await;
    assert_eq!(e.run(&mut RunState::default()).await, Outcome::Done);
    let mut places: Vec<String> = e.appended_subject("In two folders").into_iter().map(|(f, _, _)| f).collect();
    places.sort();
    assert_eq!(places, vec!["Clients", "Invoices"]);

    let (r, uid, other) = make();
    r.set_email_id("Clients", uid, "M1a2b");
    r.set_email_id("Invoices", other, "M1a2b");
    let e = env(r).await;
    e.start().await;
    assert_eq!(e.run(&mut RunState::default()).await, Outcome::Done);
    assert_eq!(e.folder_of("In two folders").as_deref(), Some("Clients"));
    let keys = e.q(|c| {
        let mut st = c.prepare("SELECT message_key FROM fetch_ledger").map_err(|e| e.to_string())?;
        let rows = st.query_map([], |r| r.get::<_, String>(0)).map_err(|e| e.to_string())?;
        rows.collect::<Result<Vec<_>, _>>().map_err(|e| e.to_string())
    })
    .await;
    assert_eq!(keys, vec!["imp:oid:M1a2b".to_string()]);
}

/// A folder renumbered at the source (UIDVALIDITY changed): gone through
/// again, its messages found by fingerprint, only the new one imported, and
/// the counts stay right.
#[tokio::test]
async fn a_renumbered_folder_imports_nothing_twice() {
    let e = env(mailbox()).await;
    e.start().await;
    assert_eq!(e.run(&mut RunState::default()).await, Outcome::Done);
    e.remote.renumber("Work/Clients");
    e.remote.renumber("INBOX");
    e.remote.add("Work/Clients", Some("<later@x.example>"), "Later", 1, &[]);
    e.resume().await;
    assert_eq!(e.run(&mut RunState::default()).await, Outcome::Done);
    assert_eq!(e.appended().len(), 7, "only the new one");
    assert_eq!(e.folder_of("Later").as_deref(), Some("Work/Clients"));
    let c = e.counts().await;
    assert_eq!((c.processed, c.imported), (8, 7));
    // Settled at the new UIDs: a third run reads no headers again.
    e.resume().await;
    assert_eq!(e.run(&mut RunState::default()).await, Outcome::Done);
    assert_eq!(e.appended().len(), 7);
}

/// A renumbering in the middle of a run: the run stops, the next one starts
/// that folder over without importing anything twice.
#[tokio::test]
async fn renumbered_during_a_run() {
    let r = mailbox();
    for i in 0..5 {
        r.add("Work", Some(&format!("<w{i}@x.example>")), &format!("Work {i}"), 10 + i, &[]);
    }
    // The 3rd EXAMINE of Work (the reconnect after a failed download) finds it renumbered.
    let bad = r.uids("Work")[2];
    {
        let mut s = r.state.lock().unwrap();
        s.renumber_on_select = Some(("Work".into(), 3));
        s.bad_body.insert(bad);
    }
    let e = env(r).await;
    e.start().await;
    let mut rs = RunState::default();
    let Outcome::Wait { reason, .. } = e.run(&mut rs).await else { panic!("waits after the renumbering") };
    assert_eq!(reason, "backoff");
    e.remote.state.lock().unwrap().bad_body.clear();
    e.clock.advance(120);
    assert_eq!(e.run(&mut rs).await, Outcome::Done);
    for i in 0..5 {
        assert_eq!(e.folder_of(&format!("Work {i}")).as_deref(), Some("Work"));
    }
    assert_eq!(e.folder_of("Work mail").as_deref(), Some("Work"));
}

/// A small budget waits for the day; Stop and a restart resume where it
/// stood; a crash between the claim and the result is settled by the
/// message's import id here.
#[tokio::test]
async fn budget_stop_resume_and_a_crash_after_the_claim() {
    let r = mailbox();
    let mut e = env(r).await;
    let one = e.remote.state.lock().unwrap().folders["INBOX"].messages[&1].raw.len() as u64;
    e.svc.import_daily_bytes = one * 2 + one / 2;
    e.start().await;
    let mut rs = RunState::default();
    let Outcome::Wait { reason, .. } = e.run(&mut rs).await else { panic!() };
    assert_eq!(reason, "budget");
    assert_eq!(e.appended().len(), 2, "two fit in the day: the inbox, newest first");
    assert!(e.folder_of("No Message-ID").is_some() && e.folder_of("Inbox mail").is_some());

    // Stopped by the user while it waits; Start resumes.
    let id = e.id;
    let now = e.clock.now();
    e.q(move |c| fi::set_state(c, id, state::STOPPED, now)).await;
    assert_eq!(e.run(&mut rs).await, Outcome::Stopped);
    e.resume().await;
    e.svc.import_daily_bytes = import::DEFAULT_DAILY_BYTES;

    // A crash right after the APPEND of the next one (Sent mail): claimed,
    // stored here, but no result.
    let sent_uid = e.remote.uids("Sent")[0];
    let key = import_imap::ledger_key(None, "Sent", 1, sent_uid);
    let k = key.clone();
    e.q(move |c| {
        fi::begin(
            c,
            &fi::ImportEntry {
                account_id: id,
                remote_folder: "Sent".into(),
                remote_uid: sent_uid,
                uid_validity: 1,
                key: k,
                gm_msgid: None,
                message_id: Some("<sent@x.example>".into()),
                size: 10,
                at: 1,
                result: "pending".into(),
                local_folder: Some("Sent".into()),
                local_uid: None,
            },
        )
        .map(|_| ())
    })
    .await;
    let header = format!("{}: {}\r\nSubject: Sent mail\r\n\r\nx", import_imap::IMPORT_ID_HEADER, e.svc.import_id(USER, e.id, &key));
    e.local.appended_dated.lock().unwrap().push(("Sent".into(), header.into_bytes(), vec![], None));

    assert_eq!(e.run(&mut RunState::default()).await, Outcome::Done);
    assert_eq!(e.appended_subject("Sent mail").len(), 1, "not stored again");
    assert_eq!(e.appended().len(), 6);
    let c = e.counts().await;
    assert_eq!((c.imported, c.drafts), (6, 1));
}

/// Throttling and connection limits wait minutes (doubling), not Gmail's hours.
#[tokio::test]
async fn a_connection_limit_waits_minutes() {
    let r = mailbox();
    r.state.lock().unwrap().fail_downloads = Some((2, FetchError::new(codes::PROTOCOL, "NO [LIMIT] Maximum number of connections from user+IP exceeded")));
    let e = env(r).await;
    e.start().await;
    let mut rs = RunState::default();
    let t0 = e.clock.now();
    assert_eq!(e.run(&mut rs).await, Outcome::Wait { until: t0 + import::THROTTLE_FIRST, reason: "throttled" });
    assert_eq!(e.run(&mut rs).await, Outcome::Wait { until: t0 + 2 * import::THROTTLE_FIRST, reason: "throttled" });
    assert_eq!(e.run(&mut rs).await, Outcome::Done);
    assert_eq!(e.appended().len(), 6);
    // A login answered with a limit is no wrong password either.
    let r = mailbox();
    r.state.lock().unwrap().connect_error = Some(FetchError::new(codes::PROTOCOL, "The other server limits this account for now").with_detail("NO [UNAVAILABLE] Too many connections"));
    let e = env(r).await;
    e.start().await;
    assert!(matches!(e.run(&mut RunState::default()).await, Outcome::Wait { reason: "throttled", .. }));
}

/// A folders import of a Gmail account uses All Mail, as Gmail's own.
#[tokio::test]
async fn gmail_still_imports_all_mail() {
    let r = FakeRemote::gmail_localised();
    r.add_gmail("[Gmail]/Alla mail", Some("<g@x.example>"), "Gmail mail", 3, &[], &["\\Inbox", "Kvitton"]);
    let e = env(r).await;
    e.start().await;
    assert_eq!(e.run(&mut RunState::default()).await, Outcome::Done);
    let (folder, msg, _) = e.appended_subject("Gmail mail").remove(0);
    assert_eq!(folder, "INBOX");
    assert!(msg.contains("X-Gmail-Labels: Inbox,Kvitton\r\n"));
}

/// The estimate lists the folders, their counts and where each goes here.
#[tokio::test]
async fn the_estimate_lists_the_folders() {
    let r = mailbox();
    r.state.lock().unwrap().delimiter = Some("/".into());
    let mut e = env(r).await;
    e.svc.import_daily_bytes = 1000;
    let est = import::estimate(&e.svc, USER, e.id).await.unwrap();
    assert_eq!(est.kind, "folders");
    let names: Vec<(&str, Option<u32>, bool)> = est.folders.iter().map(|f| (f.display.as_str(), f.messages, f.chosen)).collect();
    assert_eq!(
        names,
        vec![
            ("INBOX", Some(2), true),
            ("Sent", Some(1), true),
            ("Räkningar", Some(1), true),
            ("Work", Some(1), true),
            ("Work/Clients", Some(1), true),
            ("Junk", Some(1), false),
            ("Trash", Some(1), false),
            ("Drafts", Some(1), false),
        ]
    );
    assert_eq!(est.messages, 6, "the chosen ones");
    assert!(est.average_bytes > 50 && est.bytes == est.average_bytes * 6);
    assert_eq!(est.days as u64, est.bytes.div_ceil(1000));
    assert_eq!(e.job().await.total_estimate, Some(6));
}

/// Folders here that take no new keywords: no tags, the rest as usual.
#[tokio::test]
async fn folders_without_keywords_get_no_tags() {
    let e = env_with(mailbox(), MockImapClient::new().with_keywordless_folders(&["INBOX"])).await;
    e.start().await;
    assert_eq!(e.run(&mut RunState::default()).await, Outcome::Done);
    assert_eq!(e.appended_subject("Inbox mail")[0].2, vec!["\\Seen".to_string()]);
    assert_eq!(e.job().await.tags_ok, Some(false));
}

impl Env {
    async fn left_out(&self) -> Vec<(String, String)> {
        let id = self.id;
        self.q(move |c| fi::left_out_list(c, id)).await.into_iter().map(|l| (l.display, l.reason)).collect()
    }

    fn refuse(&self, folder: &str, times: u32, answer: &str) {
        self.remote.state.lock().unwrap().refuse_select.insert(folder.into(), (times, FetchError::new(codes::PROTOCOL, &format!("Protocol error: NO: {answer}"))));
    }
}

/// A limit or a passing fault answered to EXAMINE waits and tries the folder
/// again; it is never left out for that.
#[tokio::test]
async fn a_folder_refused_for_now_is_tried_again() {
    for answer in ["[UNAVAILABLE] Server busy", "[INUSE] Mailbox in use", "[SERVERBUG] Internal error"] {
        let e = env(mailbox()).await;
        // The count at the start opens it once, then the folder itself.
        e.refuse("Work", 2, answer);
        e.start().await;
        let mut rs = RunState::default();
        let Outcome::Wait { reason, .. } = e.run(&mut rs).await else { panic!("{answer}: waits") };
        assert_eq!(reason, if answer.contains("SERVERBUG") { "backoff" } else { "throttled" }, "{answer}");
        assert!(e.left_out().await.is_empty());
        e.clock.advance(3 * 3600);
        assert_eq!(e.run(&mut rs).await, Outcome::Done, "{answer}");
        assert_eq!(e.folder_of("Work mail").as_deref(), Some("Work"), "{answer}");
        assert!(e.left_out().await.is_empty());
    }
}

/// A folder the source refuses for good is left out, and the finished
/// import keeps saying so; once it opens, a new run imports it.
#[tokio::test]
async fn a_folder_refused_for_good_is_left_out_visibly() {
    let e = env(mailbox()).await;
    e.refuse("Work", 1000, "[NOPERM] Access denied");
    e.start().await;
    assert_eq!(e.run(&mut RunState::default()).await, Outcome::Done);
    assert_eq!(e.folder_of("Work mail"), None);
    assert_eq!(e.folder_of("Client mail").as_deref(), Some("Work/Clients"), "the others are imported");
    assert_eq!(e.left_out().await, vec![("Work".to_string(), fi::left_out::SOURCE.to_string())]);
    let id = e.id;
    let now = e.clock.now();
    let view = e.q(move |c| import::view(c, id, 1, now)).await.unwrap();
    assert_eq!(view.state, state::DONE);
    assert_eq!(view.left_out.len(), 1);
    assert!(view.left_out[0].detail.as_deref().is_some_and(|d| d.contains("NOPERM")));
    let json = serde_json::to_value(&view.left_out[0]).unwrap();
    assert_eq!(json, serde_json::json!({ "display": "Work", "reason": "source", "detail": view.left_out[0].detail }));

    e.remote.state.lock().unwrap().refuse_select.clear();
    e.resume().await;
    assert_eq!(e.run(&mut RunState::default()).await, Outcome::Done);
    assert_eq!(e.folder_of("Work mail").as_deref(), Some("Work"));
    assert!(e.left_out().await.is_empty());
}

/// A NO that does not say why is tried again a few runs before the folder
/// is left out; a folder removed at the source meanwhile is just passed.
#[tokio::test]
async fn a_folder_refused_without_a_reason_and_one_removed() {
    let e = env(mailbox()).await;
    e.refuse("Work", 1000, "Mailbox cannot be opened");
    e.start().await;
    let mut rs = RunState::default();
    for _ in 1..import::MAX_TRIES {
        assert!(matches!(e.run(&mut rs).await, Outcome::Wait { reason: "backoff", .. }));
        assert!(e.left_out().await.is_empty());
        e.clock.advance(3600);
    }
    assert_eq!(e.run(&mut rs).await, Outcome::Done);
    assert_eq!(e.left_out().await, vec![("Work".to_string(), "source".to_string())]);

    // Listed at the start, removed at the source when it was opened (the
    // count at the start opens it first).
    let r = mailbox();
    r.state.lock().unwrap().remove_on_select = Some(("Work".into(), 2));
    let e = env(r).await;
    e.start().await;
    assert_eq!(e.run(&mut RunState::default()).await, Outcome::Done);
    assert!(e.left_out().await.is_empty(), "removed at the source: nothing left to import");
    assert_eq!(e.folder_of("Client mail").as_deref(), Some("Work/Clients"));
}

/// A folder that cannot be made here is left out, and that stays on the job
/// after it is done (it used to be an error the end of the run cleared).
#[tokio::test]
async fn a_folder_that_cannot_be_made_here_stays_noted_after_done() {
    let e = env_with(mailbox(), MockImapClient::new().with_unopenable_folders(&["Work/Clients"])).await;
    e.start().await;
    assert_eq!(e.run(&mut RunState::default()).await, Outcome::Done);
    assert_eq!(e.folder_of("Client mail"), None);
    assert_eq!(e.folder_of("Work mail").as_deref(), Some("Work"));
    assert_eq!(e.left_out().await, vec![("Work/Clients".to_string(), fi::left_out::HERE.to_string())]);
    assert_eq!(e.job().await.state, state::DONE);
}

/// Two accounts whose folders have the same UIDVALIDITY and UIDs: a claim of
/// the second that was cut off is not settled by the first one's message
/// here (the import id is keyed per account, and with the server's secret,
/// so a sender cannot plant it either).
#[tokio::test]
async fn an_interrupted_claim_never_adopts_another_accounts_message() {
    let e = env(mailbox()).await;
    e.start().await;
    assert_eq!(e.run(&mut RunState::default()).await, Outcome::Done);
    // A second account on a server numbered the same way.
    let seal = e.svc.sealer(USER);
    let f = fa::AccountFields { name: "Second".into(), username: "bob@example.com".into(), ..fields() };
    let id2 = e.q(move |c| fa::insert_account_sealed(c, &f, |id| seal(id, b"secret"), 1)).await;
    let (now, key) = (e.clock.now(), import_imap::ledger_key(None, "INBOX", 1, 1));
    let k = key.clone();
    e.q(move |c| {
        fi::set_kind(c, id2, Some(&fi::FolderChoices::default()), now)?;
        fi::start(c, id2, now)?;
        fi::begin(
            c,
            &fi::ImportEntry {
                account_id: id2,
                remote_folder: "INBOX".into(),
                remote_uid: 1,
                uid_validity: 1,
                key: k,
                gm_msgid: None,
                message_id: Some("<inbox@x.example>".into()),
                size: 10,
                at: 1,
                result: "pending".into(),
                local_folder: Some("INBOX".into()),
                local_uid: None,
            },
        )
        .map(|_| ())
    })
    .await;
    assert_ne!(e.svc.import_id(USER, e.id, &key), e.svc.import_id(USER, id2, &key));
    assert_eq!(import::run_once(&e.svc, USER, id2, &e.clock, &mut RunState::default(), &e.stop).await, Outcome::Done);
    let k = key.clone();
    let rows = e.q(move |c| fi::rows(c, id2, &[k])).await;
    assert_ne!(rows[&key].0, "import", "not settled by the first account's copy");
    assert_eq!(rows[&key].0, "local", "it is here already (from the first account), by its Message-ID");
}

/// A damaged item the source answers with a limit every time (Exchange's
/// "Server Unavailable. 15"): waited for a few times, then recorded as
/// failed, and the rest of the account is imported.
#[tokio::test]
async fn a_damaged_item_answered_with_a_limit_does_not_stall_the_import() {
    // Its headers answered so (and its body), or only its body.
    for headers in [true, false] {
        let r = mailbox();
        let bad = r.add("Work", Some("<damaged@x.example>"), "Damaged", 40, &[]);
        let e = env(r).await;
        e.start().await;
        let mut rs = RunState::default();
        {
            let mut s = e.remote.state.lock().unwrap();
            if headers { &mut s.throttle_uids } else { &mut s.throttle_bodies }.insert(("Work".into(), bad));
        }
        let mut waits = 0;
        let outcome = loop {
            match e.run(&mut rs).await {
                Outcome::Wait { reason, .. } => {
                    assert_eq!(reason, "throttled");
                    waits += 1;
                    assert!(waits < 10, "stalled");
                    e.clock.advance(3 * 3600);
                }
                o => break o,
            }
        };
        assert_eq!(outcome, Outcome::Done, "headers {headers}");
        assert_eq!(waits, import_imap::POISON_TRIES - 1, "headers {headers}");
        assert_eq!(e.folder_of("Damaged"), None);
        assert_eq!(e.folder_of("Work mail").as_deref(), Some("Work"), "the rest of its folder");
        assert_eq!(e.folder_of("A bill").as_deref(), Some("R&AOQ-kningar"), "and the folders after it");
        let c = e.counts().await;
        assert_eq!(c.failed, 1, "headers {headers}");
    }
}

/// A folder with one message whose header FETCH hits a dropped connection
/// once: read again after the reconnect, not recorded as failed for good.
#[tokio::test]
async fn a_single_message_is_read_again_after_a_dropped_connection() {
    let r = FakeRemote::new();
    r.folder("Lonely", &[]);
    r.add("Lonely", Some("<one@x.example>"), "Only one", 5, &[]);
    let e = env(r).await;
    e.start_with(&[("INBOX", false)], None).await;
    e.remote.state.lock().unwrap().fail_metas = 1;
    assert_eq!(e.run(&mut RunState::default()).await, Outcome::Done);
    assert_eq!(e.folder_of("Only one").as_deref(), Some("Lonely"));
    assert_eq!(e.counts().await.failed, 0);
    // Failing twice in a row: then it is recorded as failed.
    let r = FakeRemote::new();
    r.folder("Lonely", &[]);
    r.add("Lonely", Some("<one@x.example>"), "Only one", 5, &[]);
    let e = env(r).await;
    e.start_with(&[("INBOX", false)], None).await;
    e.remote.state.lock().unwrap().fail_metas = 2;
    assert_eq!(e.run(&mut RunState::default()).await, Outcome::Done);
    assert_eq!(e.counts().await.failed, 1);
}

/// A message marked \Deleted at the source (a client that purges later) is
/// not imported as live mail, and is counted; undeleted there, a later run
/// imports it.
#[tokio::test]
async fn messages_marked_deleted_at_the_source_are_not_imported() {
    let r = mailbox();
    let uid = r.add("Work", Some("<purge@x.example>"), "Marked deleted", 3, &["\\Seen", "\\Deleted"]);
    let e = env(r).await;
    e.start().await;
    assert_eq!(e.run(&mut RunState::default()).await, Outcome::Done);
    assert_eq!(e.folder_of("Marked deleted"), None);
    let c = e.counts().await;
    assert_eq!((c.deleted_at_source, c.imported, c.failed), (1, 6, 0));

    e.remote.state.lock().unwrap().folders.get_mut("Work").unwrap().messages.get_mut(&uid).unwrap().flags = vec!["\\Seen".into()];
    e.resume().await;
    assert_eq!(e.run(&mut RunState::default()).await, Outcome::Done);
    assert_eq!(e.folder_of("Marked deleted").as_deref(), Some("Work"));
    let c = e.counts().await;
    assert_eq!((c.deleted_at_source, c.imported), (0, 7));
}

/// The folders here cannot be listed (a cached session the server closed):
/// tried once more; failing again, the run waits instead of planning with
/// defaults (folders named Sent, Junk, ... made beside the real ones).
#[tokio::test]
async fn a_failed_list_here_is_retried_then_waits() {
    let e = env(mailbox()).await;
    e.start().await;
    *e.local.list_failures.lock().unwrap() = 1;
    assert_eq!(e.run(&mut RunState::default()).await, Outcome::Done, "once: tried again");
    assert_eq!(e.appended().len(), 6);

    let e = env(mailbox()).await;
    e.start().await;
    *e.local.list_failures.lock().unwrap() = 2;
    let Outcome::Wait { reason, .. } = e.run(&mut RunState::default()).await else { panic!("waits") };
    assert_eq!(reason, "backoff");
    assert!(e.appended().is_empty() && e.local.created_folders.lock().unwrap().is_empty(), "nothing planned on defaults");
    assert!(e.job().await.last_error.unwrap().contains("cannot be listed"));
    e.clock.advance(3600);
    assert_eq!(e.run(&mut RunState::default()).await, Outcome::Done);
}

/// Two different mails with one Message-ID in one folder (a script, some
/// devices): both come in; the same mail twice there comes once.
#[tokio::test]
async fn one_message_id_for_two_different_mails_in_a_folder() {
    let r = FakeRemote::new();
    r.folder("Alerts", &[]);
    r.add("Alerts", Some("<fixed@x.example>"), "Disk full", 3, &[]);
    r.add("Alerts", Some("<fixed@x.example>"), "Disk is fine again, a longer subject", 2, &[]);
    let same = r.add("Alerts", Some("<twice@x.example>"), "Twice", 4, &[]);
    let e = env(r.clone()).await;
    // The very same mail filed twice in the folder.
    {
        let mut s = r.state.lock().unwrap();
        let f = s.folders.get_mut("Alerts").unwrap();
        let m = f.messages[&same].clone();
        let uid = f.next_uid;
        f.next_uid += 1;
        f.messages.insert(uid, m);
    }
    e.start_with(&[("INBOX", false)], None).await;
    assert_eq!(e.run(&mut RunState::default()).await, Outcome::Done);
    assert_eq!(e.folder_of("Disk full").as_deref(), Some("Alerts"));
    assert_eq!(e.folder_of("Disk is fine again, a longer subject").as_deref(), Some("Alerts"));
    assert_eq!(e.folder_of("Twice").as_deref(), Some("Alerts"), "once");
    let c = e.counts().await;
    assert_eq!((c.imported, c.already_here), (3, 1));
}
