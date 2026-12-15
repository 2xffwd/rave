//! Internal stats: counting in memory, writing per user, reading a year.

use std::sync::Arc;

use super::*;
use crate::smtp::types::{AttachmentData, SendableMessage};

const USER: &str = "a1b2c3";

struct Env {
    _tmp: tempfile::TempDir,
    dir: String,
    pool: Arc<DbPoolManager>,
}

fn env() -> Env {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().to_str().unwrap().to_string();
    crate::auth::user_data::provision_user_data(&dir, USER).unwrap();
    let pool = Arc::new(DbPoolManager::new(dir.clone(), 2, Duration::from_secs(60), 10));
    Env { _tmp: tmp, dir, pool }
}

async fn read<T: Send + 'static>(e: &Env, f: impl FnOnce(&Connection) -> Result<T, String> + Send + 'static) -> T {
    db::pool::with_user_db(&e.pool, USER, f).await.unwrap()
}

/// The UTC hour (seconds / 3600) of an RFC 3339 time.
fn hour(t: &str) -> i64 {
    chrono::DateTime::parse_from_rfc3339(t).unwrap().timestamp().div_euclid(3600)
}

fn message(subject: &str) -> SendableMessage {
    SendableMessage {
        from: "alice@example.com".into(),
        to: vec!["bob@example.com".into()],
        cc: vec![],
        bcc: vec![],
        subject: subject.into(),
        text_body: "Hello Bob, the secret plan".into(),
        html_body: None,
        in_reply_to: None,
        reply_to: None,
        references: None,
        attachments: vec![
            AttachmentData { filename: "plan.pdf".into(), content_type: "application/pdf".into(), data: vec![0; 1000], content_id: None },
            AttachmentData { filename: "logo.png".into(), content_type: "image/png".into(), data: vec![0; 100], content_id: Some("logo".into()) },
        ],
        auto_submitted: false,
        filter_forward: false,
        pgp: None,
        calendar: None,
    }
}

#[tokio::test]
async fn counts_are_kept_in_memory_until_flushed_then_added_up() {
    let e = env();
    let stats = e.pool.stats();
    stats.bump(USER, Key::Searches);
    stats.add(USER, Key::Searches, 2);
    stats.add(USER, Key::DraftsDiscarded, 0);
    assert_eq!(stats.pending(USER, Key::Searches), 3);
    // Nothing written yet: no database work per count.
    let year_now = Utc::now().year();
    assert!(read(&e, move |c| year(c, year_now)).await.totals.is_empty());

    flush_user(&e.pool, USER).await;
    assert_eq!(stats.pending(USER, Key::Searches), 0, "taken by the flush");
    stats.bump(USER, Key::Searches);
    flush_all(&e.pool).await;
    let y = read(&e, move |c| year(c, year_now)).await;
    assert_eq!(y.totals.get("searches"), Some(&4), "upserted onto the month's row");
    assert!(!y.totals.contains_key("drafts.discarded"), "a zero is not written");
    assert_eq!(y.months.get(&Utc::now().month()).and_then(|m| m.get("searches")), Some(&4));
}

#[tokio::test]
async fn months_and_hours_are_the_users_time_zone() {
    let e = env();
    read(&e, |c| {
        c.execute("INSERT INTO calendar_settings (id, time_zone) VALUES (1, 'Europe/Stockholm')
                   ON CONFLICT (id) DO UPDATE SET time_zone = excluded.time_zone", [])
            .map(|_| ())
            .map_err(|e| e.to_string())
    })
    .await;
    let stats = e.pool.stats();
    // 23:30 UTC on Wednesday 31 December 2025 is 00:30 on Thursday 1 January 2026 in Stockholm.
    stats.mail_sent_at(USER, 500, 1, true, false, hour("2025-12-31T23:30:00Z"));
    // And one on a Saturday afternoon in June (UTC+2): 13:10 UTC is 15:10.
    stats.mail_sent_at(USER, 700, 0, false, true, hour("2026-06-13T13:10:00Z"));
    flush_user(&e.pool, USER).await;

    let y = read(&e, |c| year(c, 2026)).await;
    assert_eq!(y.totals.get("mail.sent"), Some(&2));
    assert_eq!(y.totals.get("mail.sent.bytes"), Some(&1200));
    assert_eq!(y.totals.get("mail.sent.attachments"), Some(&1));
    assert_eq!(y.totals.get("mail.replied"), Some(&1));
    assert_eq!(y.totals.get("mail.forwarded"), Some(&1));
    assert_eq!(y.months[&1].get("mail.sent"), Some(&1));
    assert_eq!(y.months[&6].get("mail.sent"), Some(&1));
    let grid = y.hours["mail.sent"];
    assert_eq!(grid[3][0], 1, "Thursday 00:00");
    assert_eq!(grid[5][15], 1, "Saturday 15:00");
    assert_eq!(grid.iter().flatten().sum::<u64>(), 2);
    assert!(read(&e, |c| year(c, 2025)).await.totals.is_empty(), "not in UTC's year");
}

#[tokio::test]
async fn a_sent_message_counts_size_attachments_replies_and_forwards() {
    let e = env();
    let stats = e.pool.stats();
    stats.sent_message(USER, &message("Plans"));
    assert_eq!(stats.pending(USER, Key::MailSent), 1);
    assert_eq!(stats.pending(USER, Key::MailSentAttachments), 1, "not the inline image");
    assert_eq!(stats.pending(USER, Key::MailSentBytes), (26 + 1000 + 100) as u64);
    assert_eq!(stats.pending(USER, Key::MailReplied) + stats.pending(USER, Key::MailForwarded), 0);

    let mut reply = message("Re: Plans");
    reply.in_reply_to = Some("<1@example.com>".into());
    stats.sent_message(USER, &reply);
    stats.sent_message(USER, &message("Fwd: Plans"));
    let mut attached = message("Look at this");
    attached.attachments.push(AttachmentData { filename: "m.eml".into(), content_type: "message/rfc822".into(), data: vec![1], content_id: None });
    stats.sent_message(USER, &attached);
    assert_eq!(stats.pending(USER, Key::MailReplied), 1);
    assert_eq!(stats.pending(USER, Key::MailForwarded), 2);
    assert_eq!(stats.pending(USER, Key::MailSent), 4);
}

#[tokio::test]
async fn nothing_but_fixed_keys_and_numbers_is_stored() {
    let e = env();
    let stats = e.pool.stats();
    stats.sent_message(USER, &message("The secret plan for bob@example.com"));
    stats.chat_message(USER, Some("whatsapp"), true, &serde_json::json!({"msgtype": "m.text", "body": "hi bob@example.com"}));
    stats.chat_message(USER, Some("@evil:example.com"), false, &serde_json::json!({"msgtype": "m.text", "body": "x"}));
    flush_user(&e.pool, USER).await;
    let rows: Vec<String> = read(&e, |c| {
        let mut out = Vec::new();
        for sql in ["SELECT key FROM internal_stats", "SELECT series FROM internal_stats_hours"] {
            let mut stmt = c.prepare(sql).map_err(|e| e.to_string())?;
            out.extend(stmt.query_map([], |r| r.get::<_, String>(0)).map_err(|e| e.to_string())?.map(Result::unwrap));
        }
        Ok(out)
    })
    .await;
    assert!(!rows.is_empty());
    for key in &rows {
        assert!(key.chars().all(|c| c.is_ascii_lowercase() || c == '.' || c == '_'), "{key}");
    }
    assert!(rows.contains(&"chat.received.other".to_string()), "an unknown network is 'other', not its name");
    // The whole database file holds no address or subject from the counts.
    flush_all(&e.pool).await;
    e.pool.close_all();
    let raw = std::fs::read(std::path::Path::new(&e.dir).join(USER).join("db.sqlite")).unwrap();
    let text = String::from_utf8_lossy(&raw);
    assert!(!text.contains("bob@example.com") && !text.contains("secret plan") && !text.contains("evil"));
}

#[tokio::test]
async fn chat_messages_count_per_network_with_voice_and_files() {
    let e = env();
    let stats = e.pool.stats();
    let text = serde_json::json!({"msgtype": "m.text", "body": "hi"});
    let voice = serde_json::json!({"msgtype": "m.audio", "body": "v.ogg", "org.matrix.msc3245.voice": {}});
    let photo = serde_json::json!({"msgtype": "m.image", "body": "p.jpg"});
    stats.chat_message(USER, Some("whatsapp"), true, &text);
    stats.chat_message(USER, Some("whatsapp"), true, &voice);
    stats.chat_message(USER, Some("signal"), true, &photo);
    stats.chat_message(USER, None, true, &text);
    stats.chat_message(USER, Some("whatsapp"), false, &voice);
    stats.chat_message(USER, Some("telegram"), false, &text);
    stats.chat_message(USER, Some("telegram"), false, &text);
    assert_eq!(stats.pending(USER, Key::ChatSent(Net::Whatsapp)), 2);
    assert_eq!(stats.pending(USER, Key::ChatSent(Net::Signal)), 1);
    assert_eq!(stats.pending(USER, Key::ChatSent(Net::Matrix)), 1);
    assert_eq!(stats.pending(USER, Key::ChatReceived(Net::Whatsapp)), 1);
    assert_eq!(stats.pending(USER, Key::ChatReceived(Net::Telegram)), 2);
    assert_eq!(stats.pending(USER, Key::ChatVoice), 1, "only the user's own");
    assert_eq!(stats.pending(USER, Key::ChatFiles), 1);
    flush_user(&e.pool, USER).await;
    let y = read(&e, |c| year(c, Utc::now().year())).await;
    assert_eq!(y.totals.get("chat.sent.whatsapp"), Some(&2));
    assert_eq!(y.totals.get("chat.received.telegram"), Some(&2));
    assert_eq!(y.hours["chat.sent"].iter().flatten().sum::<u64>(), 4, "the user's own messages by hour");
    assert_eq!(Net::of(Some("gmessages")), Net::Gmessages);
    assert_eq!(Net::of(Some("")), Net::Matrix);
}

#[test]
fn the_switch_turns_counting_off() {
    for off in ["false", "FALSE", " 0", "off", "no"] {
        assert!(!enabled_by(Some(off)), "{off}");
    }
    for on in [None, Some("true"), Some("1"), Some("")] {
        assert!(enabled_by(on), "{on:?}");
    }
    let c = Counters::new(false);
    c.bump(USER, Key::Searches);
    c.sent_message(USER, &message("x"));
    c.chat_message(USER, None, true, &serde_json::json!({}));
    assert!(c.pending_for(USER).is_none());
    c.set_enabled(true);
    c.bump(USER, Key::Searches);
    assert_eq!(c.pending(USER, Key::Searches), 1);
}

#[tokio::test]
async fn no_database_is_made_for_counts_and_a_deleted_user_is_dropped() {
    let e = env();
    let stats = e.pool.stats();
    stats.bump("ffff00", Key::Searches);
    flush_all(&e.pool).await;
    assert!(!e.pool.has_user_db("ffff00"));
    assert!(!std::path::Path::new(&e.dir).join("ffff00").exists());

    stats.bump(USER, Key::Searches);
    stats.forget(USER);
    assert_eq!(stats.pending(USER, Key::Searches), 0);
    // Shut down (being deleted, disabled): not written.
    stats.bump(USER, Key::Searches);
    e.pool.gate().close(USER);
    flush_all(&e.pool).await;
    e.pool.gate().reopen(USER);
    assert!(read(&e, |c| year(c, Utc::now().year())).await.totals.is_empty());
}

#[tokio::test]
async fn the_counts_are_in_the_users_export() {
    let e = env();
    e.pool.stats().add(USER, Key::MailImported, 3);
    // As the export route does before copying the database.
    flush_user(&e.pool, USER).await;
    let plan = crate::users::export::ExportPlan {
        login: "alice@example.com".into(),
        at: Utc::now(),
        mailboxes: vec![],
        sieve: vec![],
        rave_dirs: vec![("rave-data".into(), std::path::Path::new(&e.dir).join(USER))],
        data_dir: std::path::PathBuf::from(&e.dir),
        files_dir: None,
    };
    let (_, gz) = tokio::task::spawn_blocking(move || crate::users::export::write_archive(&plan, Vec::new()).unwrap()).await.unwrap();
    let mut ar = tar::Archive::new(flate2::read::GzDecoder::new(&gz[..]));
    let mut db_bytes = None;
    for entry in ar.entries().unwrap() {
        let mut entry = entry.unwrap();
        if entry.path().unwrap().ends_with("rave-data/db.sqlite") {
            let mut v = Vec::new();
            std::io::Read::read_to_end(&mut entry, &mut v).unwrap();
            db_bytes = Some(v);
        }
    }
    let copy = tempfile::NamedTempFile::new().unwrap();
    std::fs::write(copy.path(), db_bytes.expect("the database is exported")).unwrap();
    let conn = Connection::open(copy.path()).unwrap();
    assert_eq!(year(&conn, Utc::now().year()).unwrap().totals.get("mail.imported"), Some(&3));
}

#[tokio::test]
async fn removed_counts_trash_moves_and_deletions_outside_the_trash() {
    let e = env();
    read(&e, |c| {
        db::folders::upsert_folder(c, db::folders::UpsertFolderParams { name: "Bin", delimiter: Some("/"), parent: None, flags_csv: "\\Trash", is_subscribed: true, total_count: 0, unread_count: 0, uid_validity: 1, highest_modseq: 0 })
    })
    .await;
    let stats = e.pool.stats().clone();
    let n = read(&e, move |c| {
        stats.removed(c, USER, "INBOX", Some("Bin"), 2);
        stats.removed(c, USER, "INBOX", Some("Archive"), 5);
        stats.removed(c, USER, "Bin", None, 2);
        stats.removed(c, USER, "Archive", None, 1);
        Ok(stats.pending(USER, Key::MailDeleted))
    })
    .await;
    assert_eq!(n, 3);
}

#[tokio::test]
async fn cached_bytes_sums_the_messages_found() {
    let e = env();
    let bytes = read(&e, |c| {
        db::folders::upsert_folder(c, db::folders::UpsertFolderParams { name: "Trash", delimiter: Some("/"), parent: None, flags_csv: "\\Trash", is_subscribed: true, total_count: 0, unread_count: 0, uid_validity: 1, highest_modseq: 0 })?;
        for (uid, size) in [(1u32, 100u32), (2, 250)] {
            db::messages::upsert_message(c, "Trash", uid, db::messages::UpsertMessageParams { message_id: None, in_reply_to: None, references_header: None, subject: "s", from_address: "bob@example.com", from_name: "Bob", to_json: "[]", cc_json: "[]", date: "", date_epoch: 0, flags_csv: "", size, has_attachments: false, snippet: "", reaction: None })?;
        }
        Ok(cached_bytes(c, "Trash", &[1, 2, 9]))
    })
    .await;
    assert_eq!(bytes, 350);
}

#[test]
fn files_uploaded_new_or_as_versions_and_edited() {
    let c = Counters::new(true);
    c.file_uploaded(USER, 4096, true);
    c.file_uploaded(USER, 100, false);
    c.file_changed(USER, false);
    assert_eq!((c.pending(USER, Key::FilesUploaded), c.pending(USER, Key::FilesUploadedBytes)), (1, 4096));
    assert_eq!((c.pending(USER, Key::FilesEdited), c.pending(USER, Key::FilesVersions)), (1, 1));
}
