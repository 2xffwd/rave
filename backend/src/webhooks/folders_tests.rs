use std::sync::Arc;

use super::*;
use crate::db::folders::UpsertFolderParams;
use crate::db::messages::UpsertMessageParams;
use crate::imap::types::{EmailAddress, ImapMessageHeader};
use crate::webhooks::{MAX_PER_USER, MAX_PICKED_FOLDERS, WebhookHttp, new_hook_id};

const USER: &str = "fedcba9876543210fedcba9876543210";

fn opts(mode: MailFolders, list: &[&str]) -> HookOptions {
    HookOptions { mail_folders: mode, mail_folder_list: list.iter().map(|s| s.to_string()).collect(), ..HookOptions::default() }
}

#[test]
fn which_folders_a_hook_covers() {
    let inbox = HookOptions::default();
    assert!(inbox.covers("INBOX", "") && !inbox.covers("Receipts", "") && !inbox.beyond_inbox());

    let all = opts(MailFolders::All, &[]);
    assert!(all.covers("INBOX", "") && all.covers("Receipts", "") && all.covers("Lists/Rust", "\\HasNoChildren"));
    for (name, flags) in [
        ("Sent", ""),
        ("INBOX.Sent Items", ""),
        ("Drafts", ""),
        ("Trash", ""),
        ("Junk", ""),
        ("Skräppost", ""),
        ("Outgoing", "\\Sent"),
        ("Bin2", "\\Trash"),
        ("Bulk", "\\Junk"),
        ("[Gmail]/All Mail", "\\All"),
        ("[Gmail]/Starred", "\\Flagged"),
        ("[Gmail]/Important", "\\Important"),
        ("Snoozed", ""),
        ("INBOX/Snoozed", ""),
    ] {
        assert!(!all.covers(name, flags), "{name} is left out of all folders");
    }
    assert!(all.covers("Archive", "\\Archive"), "the archive is a folder like any");

    let picked = opts(MailFolders::Picked, &["Receipts", "Junk"]);
    assert!(picked.covers("Receipts", "") && picked.covers("Junk", "\\Junk"), "a picked folder counts even if excluded from all");
    assert!(!picked.covers("INBOX", "") && !picked.covers_inbox() && picked.beyond_inbox());
    assert!(opts(MailFolders::Picked, &["INBOX"]).covers_inbox());
    assert!(!opts(MailFolders::Picked, &["INBOX"]).beyond_inbox());
}

#[test]
fn picked_folders_are_checked() {
    let n = opts(MailFolders::Picked, &["inbox", "Receipts", "Receipts", "Lists/Rust"]).normalized().unwrap();
    assert_eq!(n.mail_folder_list, ["INBOX", "Receipts", "Lists/Rust"]);
    assert!(opts(MailFolders::Picked, &[]).normalized().is_err(), "pick at least one");
    assert!(opts(MailFolders::Picked, &[" "]).normalized().is_err());
    let many: Vec<String> = (0..=MAX_PICKED_FOLDERS).map(|i| format!("F{i}")).collect();
    let many: Vec<&str> = many.iter().map(String::as_str).collect();
    assert!(opts(MailFolders::Picked, &many).normalized().is_err());
    assert!(opts(MailFolders::All, &["Receipts"]).normalized().unwrap().mail_folder_list.is_empty());
    // Older hooks have no folder fields: the inbox.
    let old = HookOptions::parse(r#"{"chat_filter":"notify","chat_accounts":["main"]}"#);
    assert_eq!(old.mail_folders, MailFolders::Inbox);
}

#[test]
fn more_folders_ask_for_the_password_again() {
    let none = |_: &str| false;
    let sent = |f: &str| f == "Sent";
    let inbox = HookOptions::default();
    let all = opts(MailFolders::All, &[]);
    let receipts = opts(MailFolders::Picked, &["Receipts"]);
    assert!(inbox.folders_widened_by(&all, none));
    assert!(inbox.folders_widened_by(&receipts, none));
    assert!(!all.folders_widened_by(&inbox, none));
    assert!(!all.folders_widened_by(&receipts, none), "narrower");
    assert!(all.folders_widened_by(&opts(MailFolders::Picked, &["Sent"]), sent), "Sent is not in all folders");
    assert!(receipts.folders_widened_by(&inbox, none), "the inbox was not covered");
    assert!(receipts.folders_widened_by(&all, none));
    assert!(!receipts.folders_widened_by(&opts(MailFolders::Picked, &["Receipts"]), none));
    assert!(receipts.folders_widened_by(&opts(MailFolders::Picked, &["Receipts", "Lists"]), none));
    assert!(!inbox.folders_widened_by(&opts(MailFolders::Picked, &["INBOX"]), none));
}

fn meta(folder: &str, uid: u32, mid: Option<&str>, arrived: i64) -> MailMeta {
    MailMeta {
        folder: folder.into(),
        uid,
        uid_validity: 7,
        message_id: mid.map(str::to_string),
        subject: "Your receipt".into(),
        from_name: "Example Shop".into(),
        from_address: "orders@shop.example.net".into(),
        date_epoch: arrived,
        size: 10,
        has_attachments: false,
        account: None,
        arrived: Some(arrived),
    }
}

#[test]
fn dedupe_keys() {
    let m = meta("Receipts", 4, Some("<r1@shop.example.net>"), 1);
    assert_eq!(dedupe_key(&HookOptions::default(), &meta("INBOX", 4, Some("<r1@shop.example.net>"), 1)), "mail:INBOX:7:4");
    assert_eq!(dedupe_key(&opts(MailFolders::All, &[]), &m), "mail:id:<r1@shop.example.net>");
    assert_eq!(dedupe_key(&opts(MailFolders::All, &[]), &meta("Receipts", 4, None, 1)), "mail:Receipts:7:4");
}

// --- The service ---

struct Env {
    _tmp: tempfile::TempDir,
    svc: Arc<Webhooks>,
}

fn env() -> Env {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().to_str().unwrap().to_string();
    crate::auth::user_data::provision_user_data(&dir, USER).unwrap();
    let pool = Arc::new(db::pool::DbPoolManager::new(dir.clone(), 2, Duration::from_secs(600), 10));
    let server_db = Arc::new(db::server::ServerDb::open(&dir).unwrap());
    let policy = crate::calendar::http::PrivateHosts::parse_for("127.0.0.1/32", "WEBHOOK_ALLOWED_PRIVATE_HOSTS").unwrap();
    let svc = Arc::new(Webhooks::new(WebhookHttp::new(policy).unwrap(), &[9u8; 32], pool, server_db));
    Env { _tmp: tmp, svc }
}

fn hook_row(svc: &Webhooks, id: &str, o: &HookOptions) -> db::webhooks::Hook {
    db::webhooks::Hook {
        id: id.into(),
        name: "Agent".into(),
        url_sealed: svc.seal_url(USER, id, "http://127.0.0.1:9/hook"),
        url_display: "http://127.0.0.1:9".into(),
        secret_sealed: svc.seal_secret(USER, id, "whsec_x"),
        prev_secret_sealed: None,
        prev_secret_until: None,
        scopes: "mail.read".into(),
        events: EVENT_MAIL.into(),
        options: serde_json::to_string(o).unwrap(),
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
    }
}

/// A hook with these options, covering mail that arrived from `since` on.
async fn add_hook(svc: &Webhooks, o: HookOptions, since: i64) -> String {
    let id = new_hook_id();
    let h = hook_row(svc, &id, &o);
    db::pool::with_user_db(&svc.pool, USER, move |c| {
        db::webhooks::insert(c, &h, MAX_PER_USER)?;
        db::webhooks::set_mail_baseline(c, &h.id, (7, 100))?;
        db::webhooks::set_mail_since(c, &h.id, since)
    })
    .await
    .unwrap();
    svc.changed(USER);
    id
}

async fn folder(svc: &Webhooks, name: &'static str, flags: &'static str) {
    db::pool::with_user_db(&svc.pool, USER, move |c| {
        db::folders::upsert_folder(c, UpsertFolderParams { name, delimiter: Some("/"), parent: None, flags_csv: flags, is_subscribed: true, total_count: 0, unread_count: 0, uid_validity: 7, highest_modseq: 0 })
    })
    .await
    .unwrap();
}

/// The queued events: (hook, folder, uid).
async fn queued(svc: &Webhooks) -> Vec<(String, String, u64)> {
    let rows: Vec<(String, Vec<u8>)> = db::pool::with_user_db(&svc.pool, USER, |c| {
        let mut st = c.prepare("SELECT hook_id, body FROM webhook_events WHERE state = 'queued' ORDER BY id").map_err(|e| e.to_string())?;
        let rows = st.query_map([], |r| Ok((r.get(0)?, r.get(1)?))).map_err(|e| e.to_string())?;
        rows.collect::<Result<Vec<_>, _>>().map_err(|e| e.to_string())
    })
    .await
    .unwrap();
    rows.into_iter()
        .map(|(h, b)| {
            let v: serde_json::Value = serde_json::from_slice(&b).unwrap();
            assert!(v.get("snippet").is_none() && v.get("body").is_none(), "no content");
            (h, v["folder"].as_str().unwrap().to_string(), v["uid"].as_u64().unwrap())
        })
        .collect()
}

#[tokio::test]
async fn filed_mail_in_a_covered_folder_gives_an_event_with_the_folder() {
    let e = env();
    folder(&e.svc, "Receipts", "").await;
    folder(&e.svc, "Sent", "\\Sent").await;
    let all = add_hook(&e.svc, opts(MailFolders::All, &[]), 1_000).await;
    let inbox_only = add_hook(&e.svc, HookOptions::default(), 1_000).await;
    let picked = add_hook(&e.svc, opts(MailFolders::Picked, &["Sent"]), 1_000).await;

    e.svc.folder_mail_received(USER, "alex@example.com", "Receipts", vec![meta("Receipts", 5, Some("<a@x.example>"), 2_000)]).await;
    e.svc.folder_mail_received(USER, "alex@example.com", "Sent", vec![meta("Sent", 9, Some("<b@x.example>"), 2_000)]).await;
    let q = queued(&e.svc).await;
    assert!(q.contains(&(all.clone(), "Receipts".into(), 5)));
    assert!(q.contains(&(picked.clone(), "Sent".into(), 9)), "Sent when picked");
    assert!(!q.iter().any(|(h, ..)| *h == inbox_only), "an inbox hook gets nothing from other folders");
    assert!(!q.iter().any(|(h, f, _)| *h == all && f == "Sent"), "all folders leaves Sent out");
    assert_eq!(q.len(), 2);
}

#[tokio::test]
async fn mail_from_before_the_hook_covered_the_folder_gives_nothing() {
    let e = env();
    folder(&e.svc, "Receipts", "").await;
    add_hook(&e.svc, opts(MailFolders::All, &[]), 5_000).await;
    e.svc.folder_mail_received(USER, "alex@example.com", "Receipts", vec![meta("Receipts", 5, Some("<old@x.example>"), 4_999)]).await;
    assert!(queued(&e.svc).await.is_empty());
    e.svc.folder_mail_received(USER, "alex@example.com", "Receipts", vec![meta("Receipts", 6, Some("<new@x.example>"), 5_000)]).await;
    assert_eq!(queued(&e.svc).await.len(), 1);
}

#[tokio::test]
async fn one_event_per_message_whatever_folder_it_shows_up_in() {
    let e = env();
    folder(&e.svc, "Receipts", "").await;
    folder(&e.svc, "Lists", "").await;
    let id = add_hook(&e.svc, opts(MailFolders::All, &[]), 1_000).await;
    // In the inbox first (a Gmail label on inbox mail), then in a folder.
    let mut inbox = meta("INBOX", 101, Some("<dup@x.example>"), 2_000);
    inbox.arrived = None;
    e.svc.mail_received(USER, "alex@example.com", vec![inbox], false).await;
    e.svc.folder_mail_received(USER, "alex@example.com", "Receipts", vec![meta("Receipts", 5, Some("<dup@x.example>"), 2_000)]).await;
    // And the same sync seen twice.
    e.svc.folder_mail_received(USER, "alex@example.com", "Lists", vec![meta("Lists", 8, Some("<l@x.example>"), 2_000)]).await;
    e.svc.folder_mail_received(USER, "alex@example.com", "Lists", vec![meta("Lists", 8, Some("<l@x.example>"), 2_000)]).await;
    assert_eq!(queued(&e.svc).await, vec![(id.clone(), "INBOX".into(), 101), (id, "Lists".into(), 8)]);
}

#[tokio::test]
async fn a_hook_without_the_inbox_gets_no_inbox_mail() {
    let e = env();
    add_hook(&e.svc, opts(MailFolders::Picked, &["Receipts"]), 1_000).await;
    e.svc.mail_received(USER, "alex@example.com", vec![meta("INBOX", 101, Some("<i@x.example>"), 2_000)], false).await;
    assert!(queued(&e.svc).await.is_empty());
}

#[tokio::test]
async fn too_many_at_once_in_a_folder_are_not_announced() {
    let e = env();
    folder(&e.svc, "Receipts", "").await;
    let id = add_hook(&e.svc, opts(MailFolders::All, &[]), 1_000).await;
    let batch = (1..=(MAX_BURST as u32 + 1)).map(|u| meta("Receipts", u, None, 2_000)).collect();
    e.svc.folder_mail_received(USER, "alex@example.com", "Receipts", batch).await;
    assert!(queued(&e.svc).await.is_empty());
    let log = db::pool::with_user_db(&e.svc.pool, USER, move |c| db::webhooks::attempts(c, &id, 10)).await.unwrap();
    assert_eq!(log[0].error.as_deref(), Some(format!("burst:{}", MAX_BURST + 1).as_str()));
}

// --- Which stored mail is new mail ---

fn header(uid: u32, mid: &str) -> ImapMessageHeader {
    ImapMessageHeader {
        uid,
        subject: Some("Your receipt".into()),
        from: vec![EmailAddress { name: Some("Example Shop".into()), address: "orders@shop.example.net".into() }],
        to: vec![],
        date: None,
        date_epoch: 2_000,
        flags: vec![],
        has_attachments: false,
        size: 100,
        message_id: Some(mid.into()),
        in_reply_to: None,
        references: None,
        cc: vec![],
        reaction: None,
        fetched_from: Some(String::new()),
        delivered_to: vec![],
        arrived: Some(2_000),
    }
}

fn cache(c: &Connection, folder: &str, flags: &str, uid: u32, mid: &str) {
    db::folders::upsert_folder(c, UpsertFolderParams { name: folder, delimiter: Some("/"), parent: None, flags_csv: flags, is_subscribed: true, total_count: 1, unread_count: 0, uid_validity: 7, highest_modseq: 0 }).unwrap();
    db::messages::upsert_message(c, folder, uid, UpsertMessageParams { message_id: Some(mid), in_reply_to: None, references_header: None, subject: "s", from_address: "a@x.example", from_name: "", to_json: "[]", cc_json: "[]", date: "", date_epoch: 1, flags_csv: "", size: 1, has_attachments: false, snippet: "", reaction: None }).unwrap();
}

#[test]
fn arrivals_leave_out_moves_copies_and_quiet_mail() {
    let user = "arrivals-user";
    let c = db::pool::open_test_db();
    let headers = [header(1, "<filed@x.example>")];
    // No hook beyond the inbox: nothing is even looked at.
    assert!(arrivals(&c, user, "Receipts", &headers, &HashSet::new()).is_empty());
    let hook_with = |o: &HookOptions| {
        let mut h = db::webhooks::Hook {
            id: new_hook_id(),
            name: "x".into(),
            url_sealed: vec![1],
            url_display: "https://hooks.example.com".into(),
            secret_sealed: vec![1],
            prev_secret_sealed: None,
            prev_secret_until: None,
            scopes: "mail.read".into(),
            events: EVENT_MAIL.into(),
            options: String::new(),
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
        h.options = serde_json::to_string(o).unwrap();
        h
    };
    db::webhooks::insert(&c, &hook_with(&opts(MailFolders::All, &[])), MAX_PER_USER).unwrap();
    cache(&c, "Receipts", "", 1, "<filed@x.example>");

    // Filed by a filter, or delivered there from another account.
    let got = arrivals(&c, user, "Receipts", &headers, &HashSet::new());
    assert_eq!(got.len(), 1);
    assert_eq!((got[0].folder.as_str(), got[0].uid, got[0].uid_validity, got[0].arrived), ("Receipts", 1, 7, Some(2_000)));
    assert_eq!(got[0].from_address, "orders@shop.example.net");
    // The inbox has its own path.
    assert!(arrivals(&c, user, "INBOX", &headers, &HashSet::new()).is_empty());
    // Imported or muted.
    assert!(arrivals(&c, user, "Receipts", &headers, &HashSet::from([1])).is_empty());

    // Moved by the user in Rave (or seen leaving another folder by a sync).
    cache(&c, "INBOX", "", 40, "<moved@x.example>");
    note_left(&c, user, "INBOX", &[40]);
    assert!(arrivals(&c, user, "Receipts", &[header(2, "<moved@x.example>")], &HashSet::new()).is_empty());

    // Still cached in its old folder: moved by another mail program, or a copy.
    cache(&c, "Projects", "", 3, "<copy@x.example>");
    assert!(arrivals(&c, user, "Receipts", &[header(3, "<copy@x.example>")], &HashSet::new()).is_empty());
    // Gmail's All Mail holds a copy of everything: that does not count.
    cache(&c, "[Gmail]/All Mail", "\\All", 4, "<label@x.example>");
    assert_eq!(arrivals(&c, user, "Receipts", &[header(4, "<label@x.example>")], &HashSet::new()).len(), 1);
}

#[test]
fn moves_are_only_remembered_for_hooks_beyond_the_inbox() {
    let user = "left-user";
    let c = db::pool::open_test_db();
    cache(&c, "INBOX", "", 1, "<m1@x.example>");
    note_left(&c, user, "INBOX", &[1]);
    assert!(!left_recently(user, "<m1@x.example>"));
    note_left_ids(user, ["<m2@x.example>".to_string()]);
    assert!(left_recently(user, "<m2@x.example>"));
}
