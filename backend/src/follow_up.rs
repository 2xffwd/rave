//! Follow-up reminders: "Remind me if no reply in N days" on a sent message
//! (or chosen in Compose). When nobody has replied in the conversation by
//! then, the sent message comes back to the top of the inbox, unread, with a
//! note and a push notification, like snooze.
//!
//! - Set on a sent message (routes/follow_up.rs) the reminder counts from
//!   now; chosen in Compose it waits for the Outbox to send the message
//!   (`db::follow_up::attach_sent`) and counts from then.
//! - A reply is a cached message that answers the sent one or shares its
//!   conversation, newer than it, from none of the user's own addresses.
//!   The sync drops reminders that got one whenever new mail is stored
//!   (`db::follow_up::cancel_replied`), and checks again before firing.
//! - Firing runs in the user's sync worker after each cycle ([`fire_due`]),
//!   with the same watch as snooze (see `crate::snooze`): the sent message is
//!   copied into INBOX unread, where it sorts by the time it came back
//!   (`db::follow_up::bump_returned`) and is no new mail (no filter rules,
//!   vacation reply, webhook or ordinary notification; its own push says
//!   why it is back). The note shows until a reply comes, the user dismisses
//!   it, or 30 days pass.

use std::sync::{Arc, LazyLock};

use dashmap::DashMap;

use crate::db;
use crate::db::follow_up::{FollowUp, Located};
use crate::imap::client::ImapError;
use crate::realtime::events::MailEvent;
use crate::snooze::Ctx;

/// Most days a reminder can be set ahead.
pub const MAX_DAYS: i64 = 90;

/// One firing at a time per user.
static LOCKS: LazyLock<DashMap<String, Arc<tokio::sync::Mutex<()>>>> = LazyLock::new(DashMap::new);

/// What to do with a due reminder.
#[derive(Debug, PartialEq)]
enum Plan {
    /// Someone replied, or the message is gone (or only in the trash): forget it.
    Drop,
    /// The message is in INBOX already (sent to oneself): mark it unread there.
    InInbox(u32),
    /// Copy this message (cached here, or where the reminder was set and
    /// not cached yet); checked on the server before.
    Copy(String, u32, u32),
    /// Not cached: look in the Sent folder for a copy from the user.
    SearchSent(String),
    /// The server could not be asked: try again on the next cycle.
    Retry,
}

/// The sync worker's check after each cycle: bring back the sent messages
/// whose reminder is due and that got no reply. Returns how many came back.
pub async fn fire_due(ctx: Ctx<'_>) -> usize {
    let lock = LOCKS.entry(ctx.user_hash.to_string()).or_default().clone();
    let _one_at_a_time = lock.lock().await;
    let now = crate::snooze::now();
    let login = ctx.creds.email.clone();
    let due = db::pool::with_user_db(ctx.db_pool_manager, ctx.user_hash, move |conn| {
        db::follow_up::drop_orphans(conn)?;
        db::follow_up::purge_old_returned(conn, now)?;
        if !db::follow_up::has_due(conn, now) {
            return Ok((Vec::new(), Vec::new()));
        }
        let own = db::follow_up::own_addresses(conn, &login);
        let mut out: Vec<(FollowUp, Plan)> = Vec::new();
        for f in db::follow_up::due(conn, now)? {
            let plan = if db::follow_up::replied(conn, &f, &own) {
                Plan::Drop
            } else if let Some(uid) = inbox_copy(conn, &f, &own) {
                Plan::InInbox(uid)
            } else {
                match db::follow_up::locate(conn, &f, &own) {
                    Located::At(folder, uid) => {
                        let validity = f.copy.as_ref().filter(|c| c.folder == folder && c.uid == uid).map_or(0, |c| c.uid_validity);
                        Plan::Copy(folder, uid, validity)
                    }
                    Located::Trashed => Plan::Drop,
                    Located::Unknown => match &f.copy {
                        // Not cached yet (the Sent folder not synced since).
                        Some(c) if db::messages::get_single_message(conn, &c.folder, c.uid)?.is_none() => {
                            Plan::Copy(c.folder.clone(), c.uid, c.uid_validity)
                        }
                        _ => Plan::SearchSent(db::follow_up::sent_folder(conn)),
                    },
                }
            };
            out.push((f, plan));
        }
        Ok((out, own))
    })
    .await;
    let (due, own) = match due {
        Ok(d) => d,
        Err(e) => {
            tracing::warn!(error = %e, "Follow-up: could not read the reminders");
            return 0;
        }
    };

    let mut back = 0;
    for (f, plan) in due {
        let Some(mid) = f.message_id.clone() else { continue };
        let mut plan = plan;
        // A message is copied only once the server shows it is the one:
        // same UIDVALIDITY, same Message-ID; else the Sent folder is asked.
        let mut raw: Option<Vec<u8>> = None;
        for _ in 0..3 {
            plan = match plan {
                Plan::Copy(folder, uid, validity) => match fetch_checked(&ctx, &folder, uid, validity, &mid).await {
                    Ok(Some(bytes)) => {
                        raw = Some(bytes);
                        Plan::Copy(folder, uid, validity)
                    }
                    Ok(None) => {
                        let sent = db::pool::with_user_db(ctx.db_pool_manager, ctx.user_hash, |conn| Ok(db::follow_up::sent_folder(conn)))
                            .await
                            .unwrap_or_else(|_| "Sent".to_string());
                        if validity == 0 && folder == sent { Plan::Drop } else { Plan::SearchSent(sent) }
                    }
                    Err(e) => {
                        tracing::warn!(error = %e, "Follow-up: could not read the sent message, will retry");
                        Plan::Retry
                    }
                },
                Plan::SearchSent(folder) => match own_copy_in(&ctx, &folder, &mid, &own).await {
                    Ok(Some(uid)) => Plan::Copy(folder, uid, 0),
                    Ok(None) => Plan::Drop,
                    Err(e) => {
                        tracing::warn!(error = %e, "Follow-up: could not search the Sent folder, will retry");
                        Plan::Retry
                    }
                },
                other => other,
            };
            if raw.is_some() || !matches!(plan, Plan::Copy(..) | Plan::SearchSent(_)) {
                break;
            }
        }
        let uid = match plan {
            // Retried on the next cycle.
            Plan::Retry | Plan::SearchSent(_) => continue,
            Plan::Drop => {
                let id = f.id.clone();
                let _ = db::pool::with_user_db(ctx.db_pool_manager, ctx.user_hash, move |conn| db::follow_up::remove(conn, &id)).await;
                continue;
            }
            Plan::InInbox(uid) => {
                if let Err(e) = ctx.imap_client.remove_flags_bulk(ctx.creds, "INBOX", &[uid], &["\\Seen"]).await {
                    tracing::warn!(error = %e, "Follow-up: could not mark the message unread");
                }
                Some(uid)
            }
            Plan::Copy(..) => {
                let Some(raw) = raw.take() else { continue };
                // Marked before it lands, so the sync that finds it does not take it for new mail.
                crate::snooze::mark_returned(ctx.user_hash, [mid.clone()]);
                match ctx.imap_client.append_message(ctx.creds, "INBOX", &raw, &[], Some(&mid)).await {
                    Ok(uid) => uid,
                    Err(e) => {
                        tracing::warn!(error = %e, "Follow-up: could not put the message in the inbox, will retry");
                        continue;
                    }
                }
            }
        };
        crate::snooze::mark_returned(ctx.user_hash, [mid.clone()]);
        let id = f.id.clone();
        let result = db::pool::with_user_db(ctx.db_pool_manager, ctx.user_hash, move |conn| {
            db::follow_up::mark_returned(conn, &id, now, uid)?;
            db::follow_up::bump_returned(conn, "INBOX")?;
            db::folders::invalidate_folder_freshness(conn, "INBOX")
        })
        .await;
        if let Err(e) = result {
            tracing::warn!(error = %e, "Follow-up: could not record the return");
        }
        back += 1;
        if let Some(push) = crate::web_push::global()
            && let Err(e) = push.push_follow_up(ctx.user_hash, &f.id, uid, &f.subject, f.days).await
        {
            tracing::warn!(error = %e, "Follow-up: push failed");
        }
    }
    if back > 0 {
        ctx.event_bus.publish(ctx.user_hash, MailEvent::FolderUpdated { folder: Some("INBOX".to_string()) }).await;
        tracing::info!(count = back, "Follow-up: sent messages without a reply brought back");
    }
    back
}

/// The message at `folder`/`uid`, when it still is the one with Message-ID
/// `mid` (and the folder's UIDVALIDITY is `validity`, when known). None when
/// it is not (any more).
async fn fetch_checked(ctx: &Ctx<'_>, folder: &str, uid: u32, validity: u32, mid: &str) -> Result<Option<Vec<u8>>, ImapError> {
    if validity != 0 {
        let status = ctx.imap_client.folder_status_extended(ctx.creds, folder).await?;
        if status.uid_validity != validity {
            return Ok(None);
        }
    }
    let raw = match ctx.imap_client.fetch_raw_bytes(ctx.creds, folder, uid).await {
        Ok(r) => r,
        Err(ImapError::MessageNotFound { .. } | ImapError::FolderNotFound(_)) => return Ok(None),
        Err(e) => return Err(e),
    };
    Ok((message_id_of(&raw).as_deref() == Some(bare(mid))).then_some(raw))
}

/// A Message-ID without its angle brackets.
fn bare(mid: &str) -> &str {
    mid.trim().trim_start_matches('<').trim_end_matches('>')
}

/// The Message-ID of a raw message, without angle brackets.
fn message_id_of(raw: &[u8]) -> Option<String> {
    mail_parser::MessageParser::default().parse_headers(raw).and_then(|m| m.message_id().map(|s| bare(s).to_string()))
}

/// The newest message in `folder` with this Message-ID that one of `own`
/// sent (never one from someone else that carries the same id).
async fn own_copy_in(ctx: &Ctx<'_>, folder: &str, mid: &str, own: &[String]) -> Result<Option<u32>, ImapError> {
    let mut uids = ctx.imap_client.find_uids_by_message_id(ctx.creds, folder, mid).await?;
    uids.sort_unstable_by(|a, b| b.cmp(a));
    for uid in uids.into_iter().take(5) {
        let headers = ctx.imap_client.fetch_headers(ctx.creds, folder, &uid.to_string()).await?;
        let mine = headers
            .iter()
            .find(|h| h.uid == uid)
            .and_then(|h| h.from.first())
            .is_some_and(|a| own.contains(&a.address.trim().to_lowercase()));
        if mine {
            return Ok(Some(uid));
        }
    }
    Ok(None)
}

/// The message's UID in INBOX when a copy from the user is there already
/// (sent to oneself).
fn inbox_copy(conn: &rusqlite::Connection, f: &FollowUp, own: &[String]) -> Option<u32> {
    let mid = f.message_id.as_deref()?;
    let own = serde_json::to_string(own).ok()?;
    conn.query_row(
        "SELECT uid FROM messages WHERE folder = 'INBOX' AND message_id = ?1
           AND lower(from_address) IN (SELECT value FROM json_each(?2))
         ORDER BY uid DESC LIMIT 1",
        rusqlite::params![mid, own],
        |r| r.get(0),
    )
    .ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::messages::{UpsertMessageParams, upsert_message};
    use crate::imap::client::{ImapClient, ImapCredentials};
    use crate::imap::client::mock::MockImapClient;
    use crate::realtime::events::EventBus;

    fn cache(conn: &rusqlite::Connection, folder: &str, uid: u32, mid: &str, irt: Option<&str>, from: &str, epoch: i64) {
        db::folders::insert_folder_if_new(conn, folder, Some("/"), "").unwrap();
        upsert_message(conn, folder, uid, UpsertMessageParams {
            message_id: Some(mid), in_reply_to: irt, references_header: irt, subject: "Offer", from_address: from, from_name: "",
            to_json: "[]", cc_json: "[]", date: "", date_epoch: epoch, flags_csv: "\\Seen", size: 1, has_attachments: false, snippet: "", reaction: None,
        })
        .unwrap();
    }

    struct Env {
        _tmp: tempfile::TempDir,
        dbm: db::pool::DbPoolManager,
        imap: MockImapClient,
        bus: EventBus,
        creds: ImapCredentials,
        search: Arc<crate::search::engine::SearchEngine>,
    }

    fn env() -> Env {
        env_with(MockImapClient::new())
    }

    fn env_with(imap: MockImapClient) -> Env {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().to_str().unwrap().to_string();
        crate::auth::user_data::provision_user_data(&dir, "u1").unwrap();
        let dbm = db::pool::DbPoolManager::new(dir.clone(), 2, std::time::Duration::from_secs(60), 10);
        let search = Arc::new(crate::search::engine::SearchEngine::new(tmp.path().join("search")));
        Env {
            _tmp: tmp,
            dbm,
            imap,
            bus: EventBus::new(),
            creds: ImapCredentials { host: "h".into(), port: 993, tls: true, email: "alice@example.com".into(), password: "pw".into() },
            search,
        }
    }

    async fn fire(e: &Env) -> usize {
        fire_due(Ctx {
            user_hash: "u1",
            creds: &e.creds,
            imap_client: &e.imap as &dyn ImapClient,
            db_pool_manager: &e.dbm,
            event_bus: &e.bus,
            search_engine: &e.search,
        })
        .await
    }

    #[tokio::test]
    async fn no_reply_brings_the_sent_message_back_to_the_inbox() {
        let e = env_with(MockImapClient::new().with_raw_messages(vec![("Sent", 4, raw("<offer@example.com>", "alice@example.com"))]));
        let now = crate::snooze::now();
        db::pool::with_user_db(&e.dbm, "u1", move |c| {
            cache(c, "Sent", 4, "<offer@example.com>", None, "alice@example.com", now - 4 * db::follow_up::DAY);
            db::follow_up::add_sent(c, &db::follow_up::SentFollowUp { message_id: "<offer@example.com>", thread_id: Some("<offer@example.com>"), subject: "Offer", days: 3, sent_at: now - 4 * db::follow_up::DAY, remind_at: now - 60, copy: None }, now)?;
            db::follow_up::add_sent(c, &db::follow_up::SentFollowUp { message_id: "<later@example.com>", thread_id: None, subject: "Later", days: 3, sent_at: now, remind_at: now + 3 * db::follow_up::DAY, copy: None }, now)?;
            Ok(())
        })
        .await
        .unwrap();
        let mut rx = e.bus.subscribe("u1").await;

        assert_eq!(fire(&e).await, 1);
        let appended = e.imap.appended.lock().unwrap().clone();
        assert_eq!(appended.len(), 1);
        assert_eq!(appended[0].0, "INBOX");
        assert!(crate::snooze::was_returned("u1", Some("<offer@example.com>")), "no new mail");
        assert!(matches!(rx.try_recv(), Ok(MailEvent::FolderUpdated { .. })));
        let all = db::pool::with_user_db(&e.dbm, "u1", db::follow_up::list).await.unwrap();
        let offer = all.iter().find(|f| f.subject == "Offer").unwrap();
        assert!(offer.returned_at.is_some());
        assert!(all.iter().find(|f| f.subject == "Later").unwrap().returned_at.is_none());
        assert_eq!(offer.inbox_uid, Some(1), "the copy Rave appended (its APPENDUID)");

        // Once only.
        assert_eq!(fire(&e).await, 0);
        assert_eq!(e.imap.appended.lock().unwrap().len(), 1);
    }

    fn raw(mid: &str, from: &str) -> Vec<u8> {
        format!("Message-ID: {mid}\r\nFrom: {from}\r\nSubject: Offer\r\n\r\nHi").into_bytes()
    }

    /// Someone else's message carrying the sent message's Message-ID is never
    /// brought back in its place.
    #[tokio::test]
    async fn a_forged_message_id_is_not_brought_back() {
        let e = env_with(MockImapClient::new().with_raw_messages(vec![
            ("Sent", 4, raw("<offer@example.com>", "alice@example.com")),
            ("Work", 9, raw("<offer@example.com>", "mallory@example.net")),
        ]));
        let now = crate::snooze::now();
        db::pool::with_user_db(&e.dbm, "u1", move |c| {
            cache(c, "Sent", 4, "<offer@example.com>", None, "alice@example.com", now - 4 * db::follow_up::DAY);
            // Newer, from someone else, same Message-ID.
            cache(c, "Work", 9, "<offer@example.com>", None, "mallory@example.net", now - db::follow_up::DAY);
            let at = db::follow_up::SentCopy { folder: "Sent".into(), uid: 4, uid_validity: 0 };
            db::follow_up::add_sent(c, &db::follow_up::SentFollowUp { message_id: "<offer@example.com>", thread_id: None, subject: "Offer", days: 3, sent_at: now - 4 * db::follow_up::DAY, remind_at: now - 60, copy: Some(&at) }, now).map(|_| ())
        })
        .await
        .unwrap();
        assert_eq!(fire(&e).await, 1);
        assert_eq!(*e.imap.raw_fetches.lock().unwrap(), [("Sent".to_string(), 4)]);
        let appended = e.imap.appended.lock().unwrap().clone();
        assert_eq!(appended, [("INBOX".to_string(), raw("<offer@example.com>", "alice@example.com"))]);
    }

    /// The UIDs of the Sent folder changed and only someone else's message
    /// with that Message-ID is there: nothing comes back, the reminder goes.
    #[tokio::test]
    async fn a_reminder_whose_message_is_gone_never_takes_another() {
        let forged = crate::imap::client::ImapMessageHeader {
            uid: 1,
            subject: Some("Offer".into()),
            from: vec![crate::imap::client::EmailAddress { name: None, address: "mallory@example.net".into() }],
            to: vec![],
            date: None,
            date_epoch: 0,
            flags: vec![],
            has_attachments: false,
            size: 1,
            message_id: Some("<offer@example.com>".into()),
            in_reply_to: None,
            references: None,
            cc: vec![],
            reaction: None,
            fetched_from: None,
            delivered_to: vec![],
            arrived: None,
        };
        let imap = MockImapClient::new().with_raw_messages(vec![("Sent", 4, raw("<other@example.com>", "alice@example.com"))]);
        imap.add_server_message("Sent", forged);
        imap.set_uid_validity("Sent", 8);
        let e = env_with(imap);
        let now = crate::snooze::now();
        db::pool::with_user_db(&e.dbm, "u1", move |c| {
            db::folders::insert_folder_if_new(c, "Sent", Some("/"), "\\Sent")?;
            let at = db::follow_up::SentCopy { folder: "Sent".into(), uid: 4, uid_validity: 7 };
            db::follow_up::add_sent(c, &db::follow_up::SentFollowUp { message_id: "<offer@example.com>", thread_id: None, subject: "Offer", days: 3, sent_at: now - 4 * db::follow_up::DAY, remind_at: now - 60, copy: Some(&at) }, now).map(|_| ())
        })
        .await
        .unwrap();
        assert_eq!(fire(&e).await, 0);
        assert!(e.imap.appended.lock().unwrap().is_empty());
        assert!(e.imap.raw_fetches.lock().unwrap().is_empty(), "UIDVALIDITY changed: UID 4 is not read");
        let all = db::pool::with_user_db(&e.dbm, "u1", db::follow_up::list).await.unwrap();
        assert!(all.is_empty());
    }

    /// A sent message the user deleted (only in the trash) is not brought back.
    #[tokio::test]
    async fn a_message_only_in_the_trash_ends_the_reminder() {
        let e = env();
        let now = crate::snooze::now();
        db::pool::with_user_db(&e.dbm, "u1", move |c| {
            db::folders::insert_folder_if_new(c, "Trash", Some("/"), "\\Trash")?;
            cache(c, "Trash", 2, "<offer@example.com>", None, "alice@example.com", now - 4 * db::follow_up::DAY);
            db::follow_up::add_sent(c, &db::follow_up::SentFollowUp { message_id: "<offer@example.com>", thread_id: None, subject: "Offer", days: 3, sent_at: now - 4 * db::follow_up::DAY, remind_at: now - 60, copy: None }, now).map(|_| ())
        })
        .await
        .unwrap();
        assert_eq!(fire(&e).await, 0);
        assert!(e.imap.appended.lock().unwrap().is_empty());
        assert!(e.imap.raw_fetches.lock().unwrap().is_empty());
        let all = db::pool::with_user_db(&e.dbm, "u1", db::follow_up::list).await.unwrap();
        assert!(all.is_empty());
    }

    #[tokio::test]
    async fn a_reply_cancels_it() {
        let e = env();
        let now = crate::snooze::now();
        db::pool::with_user_db(&e.dbm, "u1", move |c| {
            cache(c, "Sent", 4, "<offer@example.com>", None, "alice@example.com", now - 4 * db::follow_up::DAY);
            db::follow_up::add_sent(c, &db::follow_up::SentFollowUp { message_id: "<offer@example.com>", thread_id: Some("<offer@example.com>"), subject: "Offer", days: 3, sent_at: now - 4 * db::follow_up::DAY, remind_at: now - 60, copy: None }, now)?;
            cache(c, "INBOX", 9, "<re@example.org>", Some("<offer@example.com>"), "bob@example.org", now - db::follow_up::DAY);
            Ok(())
        })
        .await
        .unwrap();
        assert_eq!(fire(&e).await, 0);
        assert!(e.imap.appended.lock().unwrap().is_empty());
        let all = db::pool::with_user_db(&e.dbm, "u1", db::follow_up::list).await.unwrap();
        assert!(all.is_empty());
    }

    #[tokio::test]
    async fn a_message_gone_from_sent_is_forgotten() {
        let e = env();
        let now = crate::snooze::now();
        db::pool::with_user_db(&e.dbm, "u1", move |c| {
            db::follow_up::add_sent(c, &db::follow_up::SentFollowUp { message_id: "<gone@example.com>", thread_id: None, subject: "Gone", days: 1, sent_at: now - 2 * db::follow_up::DAY, remind_at: now - 60, copy: None }, now).map(|_| ())
        })
        .await
        .unwrap();
        assert_eq!(fire(&e).await, 0);
        let all = db::pool::with_user_db(&e.dbm, "u1", db::follow_up::list).await.unwrap();
        assert!(all.is_empty());
    }
}
