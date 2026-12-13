//! `message.received` beyond the inbox (docs/webhooks.md, "Which folders").
//!
//! A hook covers the inbox (the default), all folders, or the folders the
//! user picked ([`MailFolders`]). The inbox keeps its own path
//! (`realtime::idle::process_new_messages`: after Rave's filter rules, with
//! the UID baseline). Mail that turns up in another folder is announced from
//! the sync that stores it (`realtime::sync::fetch_and_store_new`) when it is
//! new mail there ([`arrivals`]):
//!
//! - filed by the server's Sieve, moved out of the inbox by one of Rave's own
//!   filter rules (before it was announced there), or delivered into the
//!   folder from another account (`crate::fetch`);
//! - not moved there by the user: not moved in Rave (the app, MCP, bulk
//!   jobs, snooze: [`note_left`] at the move), not seen leaving another
//!   folder in a sync shortly before (another mail program moved it), not a
//!   copy of a message cached in another folder (Gmail's virtual *All Mail*,
//!   *Starred* and *Important* do not count);
//! - not imported, not muted, not back from snooze (as in the inbox);
//! - arrived (INTERNALDATE) at or after the hook's `mail_since` (V139): when
//!   it was made, turned on, given `message.received` or more folders.
//!
//! A hook beyond the inbox gets one event per Message-ID ([`dedupe_key`]):
//! the same message in the inbox and under a Gmail label, or moved on later,
//! is announced once.

use std::collections::{HashMap, HashSet};
use std::sync::LazyLock;
use std::time::{Duration, Instant};

use dashmap::DashMap;
use rusqlite::Connection;

use super::{EVENT_MAIL, HookOptions, MAX_BURST, MailFolders, MailMeta, Webhooks, mail_payload, new_event_id, now};
use crate::db;

pub const INBOX: &str = "INBOX";

/// Special-use flags of folders "All folders" leaves out: what the user
/// wrote, threw away or what is spam, and Gmail's virtual folders (copies of
/// mail that is in another folder too).
const EXCLUDED_FLAGS: &[&str] = &["\\Sent", "\\Drafts", "\\Trash", "\\Junk", "\\All", "\\Flagged", "\\Important"];

/// Leaf names of such folders on servers without special-use flags (trash
/// and spam names are in `folder_kind`).
const EXCLUDED_NAMES: &[&str] = &[
    "sent", "sent items", "sent messages", "sent mail", "skickat", "skickade objekt", "gesendet", "gesendete elemente",
    "envoyés", "enviados", "verzonden", "sendt", "sendte elementer", "inviata", "posta inviata", "lähetetyt",
    "drafts", "draft", "utkast", "entwürfe", "brouillons", "borradores", "concepten", "kladder", "bozze", "rascunhos",
    "luonnokset", "outbox", "templates",
];

/// Virtual folders: a message there is also in a real folder.
const VIRTUAL_FLAGS: &[&str] = &["\\All", "\\Flagged", "\\Important"];

fn has_flag(flags_csv: &str, list: &[&str]) -> bool {
    flags_csv.split([',', ' ']).any(|f| list.iter().any(|x| x.eq_ignore_ascii_case(f.trim())))
}

fn leaf(folder: &str) -> String {
    folder.rsplit(['/', '.']).next().unwrap_or(folder).trim().to_lowercase()
}

/// Whether "All folders" leaves this folder out: Sent, Drafts, Trash, Spam
/// (by special-use flag or common name), Gmail's virtual folders, an outbox
/// or templates folder, and Rave's Snoozed folder. Picking it still works.
pub fn excluded_from_all(folder: &str, flags_csv: &str) -> bool {
    has_flag(flags_csv, EXCLUDED_FLAGS)
        || crate::folder_kind::is_junk_or_trash_name(folder)
        || EXCLUDED_NAMES.contains(&leaf(folder).as_str())
        || leaf(folder) == crate::snooze::FOLDER.to_lowercase()
}

fn is_inbox(folder: &str) -> bool {
    folder.eq_ignore_ascii_case(INBOX)
}

impl HookOptions {
    /// Whether `message.received` covers the inbox.
    pub fn covers_inbox(&self) -> bool {
        self.covers_name(INBOX, |_| false)
    }

    /// Whether `message.received` covers any folder but the inbox.
    pub fn beyond_inbox(&self) -> bool {
        match self.mail_folders {
            MailFolders::Inbox => false,
            MailFolders::All => true,
            MailFolders::Picked => self.mail_folder_list.iter().any(|f| !is_inbox(f)),
        }
    }

    /// Whether `message.received` covers this folder (with its special-use flags).
    pub fn covers(&self, folder: &str, flags_csv: &str) -> bool {
        self.covers_name(folder, |f| excluded_from_all(f, flags_csv))
    }

    fn covers_name(&self, folder: &str, excluded: impl Fn(&str) -> bool) -> bool {
        match self.mail_folders {
            MailFolders::Inbox => is_inbox(folder),
            MailFolders::All => is_inbox(folder) || !excluded(folder),
            MailFolders::Picked => self.mail_folder_list.iter().any(|f| f == folder || (is_inbox(f) && is_inbox(folder))),
        }
    }

    /// Whether `new` covers a folder `self` does not (asks for the password
    /// again). `excluded`: whether "All folders" leaves a folder out.
    pub fn folders_widened_by(&self, new: &HookOptions, excluded: impl Fn(&str) -> bool) -> bool {
        match new.mail_folders {
            MailFolders::Inbox => !self.covers_inbox(),
            MailFolders::All => self.mail_folders != MailFolders::All,
            MailFolders::Picked => new.mail_folder_list.iter().any(|f| !self.covers_name(f, &excluded)),
        }
    }
}

/// The queue's dedupe key for a message to a hook: a hook beyond the inbox
/// gets a Message-ID once whatever folder it shows up in; otherwise (and
/// without a Message-ID) once per folder, UIDVALIDITY and UID.
pub fn dedupe_key(opts: &HookOptions, m: &MailMeta) -> String {
    match m.message_id.as_deref().map(str::trim).filter(|id| !id.is_empty()) {
        Some(id) if opts.beyond_inbox() => format!("mail:id:{id}"),
        _ => format!("mail:{}:{}:{}", m.folder, m.uid_validity, m.uid),
    }
}

/// How long a message that left a folder stays known as moved (the sync of
/// the folder it went to finds it there within a cycle or two).
const LEFT_TTL: Duration = Duration::from_secs(30 * 60);

/// Message-IDs per user that recently left a folder (moved by the user in
/// Rave, or gone from a folder in a sync): found in another folder, they are
/// a move, not new mail.
static LEFT: LazyLock<DashMap<String, HashMap<String, Instant>>> = LazyLock::new(DashMap::new);

/// These cached messages of `folder` are leaving it (moved by the user, or
/// found gone by a sync). Call before their cache rows go. Only remembered
/// while one of the user's hooks covers folders beyond the inbox.
pub fn note_left(conn: &Connection, user_hash: &str, folder: &str, uids: &[u32]) {
    if uids.is_empty() || !db::webhooks::any_beyond_inbox(conn) {
        return;
    }
    let Ok(mut stmt) = conn.prepare_cached("SELECT message_id FROM messages WHERE folder = ?1 AND uid = ?2") else { return };
    let ids: Vec<String> = uids
        .iter()
        .filter_map(|uid| stmt.query_row(rusqlite::params![folder, uid], |r| r.get::<_, Option<String>>(0)).ok().flatten())
        .collect();
    note_left_ids(user_hash, ids);
}

pub fn note_left_ids(user_hash: &str, message_ids: impl IntoIterator<Item = String>) {
    let mut ids = message_ids.into_iter().map(|m| m.trim().to_string()).filter(|m| !m.is_empty()).peekable();
    if ids.peek().is_none() {
        return;
    }
    let mut entry = LEFT.entry(user_hash.to_string()).or_default();
    entry.retain(|_, at| at.elapsed() < LEFT_TTL);
    for mid in ids {
        entry.insert(mid, Instant::now());
    }
}

/// Whether this message recently left one of the user's folders.
pub fn left_recently(user_hash: &str, message_id: &str) -> bool {
    LEFT.get(user_hash).and_then(|m| m.get(message_id.trim()).map(|at| at.elapsed() < LEFT_TTL)).unwrap_or(false)
}

/// Whether a message with this Message-ID is cached in another folder that
/// is not a virtual one.
fn cached_in_other_folder(conn: &Connection, folder: &str, message_id: &str) -> bool {
    let Ok(mut stmt) = conn.prepare_cached(
        "SELECT DISTINCT m.folder, COALESCE(f.flags, '') FROM messages m LEFT JOIN folders f ON f.name = m.folder
         WHERE m.message_id = ?1 AND m.folder <> ?2",
    ) else {
        return false;
    };
    let Ok(rows) = stmt.query_map(rusqlite::params![message_id, folder], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))) else {
        return false;
    };
    rows.flatten().any(|(_, flags)| !has_flag(&flags, VIRTUAL_FLAGS))
}

/// Of messages a sync just stored in `folder` (not the inbox), those that
/// are new mail there (see the module notes); `quiet`: UIDs that are no news
/// (imported, muted). Empty unless a hook covers folders beyond the inbox.
pub fn arrivals(
    conn: &Connection,
    user_hash: &str,
    folder: &str,
    headers: &[crate::imap::types::ImapMessageHeader],
    quiet: &HashSet<u32>,
) -> Vec<MailMeta> {
    if is_inbox(folder) || headers.is_empty() || !db::webhooks::any_beyond_inbox(conn) {
        return Vec::new();
    }
    let uid_validity = db::folders::get_folder(conn, folder).ok().flatten().map_or(0, |f| f.uid_validity);
    headers
        .iter()
        .filter(|h| !quiet.contains(&h.uid))
        .filter(|h| {
            let Some(mid) = h.message_id.as_deref().map(str::trim).filter(|m| !m.is_empty()) else { return true };
            !crate::snooze::was_returned(user_hash, Some(mid))
                && !crate::mute::was_moved_in(user_hash, Some(mid))
                && !left_recently(user_hash, mid)
                && !cached_in_other_folder(conn, folder, mid)
        })
        .map(|h| {
            let from = h.from.first();
            MailMeta {
                folder: folder.to_string(),
                uid: h.uid,
                uid_validity,
                message_id: h.message_id.clone(),
                subject: h.subject.clone().unwrap_or_default(),
                from_name: from.and_then(|a| a.name.clone()).unwrap_or_default(),
                from_address: from.map(|a| a.address.clone()).unwrap_or_default(),
                date_epoch: h.date_epoch,
                size: h.size,
                has_attachments: h.has_attachments,
                account: h.fetched_from.clone().filter(|s| !s.is_empty()),
                arrived: h.arrived,
            }
        })
        .collect()
}

impl Webhooks {
    /// New mail in a folder other than the inbox ([`arrivals`]): one event
    /// per message for each hook that covers the folder, for mail that
    /// arrived since the hook's `mail_since`.
    pub async fn folder_mail_received(&self, user: &str, login: &str, folder: &str, messages: Vec<MailMeta>) {
        if messages.is_empty() || is_inbox(folder) || !self.wants_mail(user).await {
            return;
        }
        let (login, folder) = (login.to_string(), folder.to_string());
        let res = db::pool::with_user_db(&self.pool, user, move |c| {
            let flags = db::folders::get_folder(c, &folder)?.map(|f| f.flags).unwrap_or_default();
            let at = now();
            let ids: Vec<String> = messages.iter().map(|_| new_event_id()).collect();
            let (mut queued, mut bursts) = (0usize, Vec::new());
            for h in db::webhooks::enabled_for(c, EVENT_MAIL)? {
                let opts = HookOptions::parse(&h.options);
                if !opts.covers(&folder, &flags) {
                    continue;
                }
                let since = db::webhooks::mail_since(c, &h.id)?;
                if since == 0 {
                    // Not known (a hook from before V139 given folders some
                    // other way): from now on.
                    db::webhooks::set_mail_since(c, &h.id, at)?;
                    continue;
                }
                let picked: Vec<usize> =
                    (0..messages.len()).filter(|i| messages[*i].arrived.unwrap_or(messages[*i].date_epoch) >= since).collect();
                if picked.len() > MAX_BURST {
                    db::webhooks::record_attempt(
                        c,
                        &h.id,
                        &db::webhooks::Attempt {
                            event_id: String::new(),
                            event_type: EVENT_MAIL.into(),
                            at,
                            attempt: 0,
                            status: None,
                            error: Some(format!("burst:{}", picked.len())),
                            duration_ms: 0,
                        },
                    )?;
                    bursts.push(picked.len());
                    continue;
                }
                for i in picked {
                    let m = &messages[i];
                    let dedupe = dedupe_key(&opts, m);
                    let body = mail_payload(&ids[i], at, &login, &h.id, m).to_string();
                    let delivery = new_event_id();
                    let e = db::webhooks::NewEvent {
                        hook_id: &h.id,
                        event_id: &ids[i],
                        delivery_id: &delivery,
                        event_type: EVENT_MAIL,
                        dedupe_key: &dedupe,
                        body: body.as_bytes(),
                        now: at,
                    };
                    if db::webhooks::enqueue(c, &e)? {
                        queued += 1;
                    }
                }
            }
            Ok((queued, bursts))
        })
        .await;
        match res {
            Ok((queued, bursts)) => {
                for n in bursts {
                    tracing::info!(messages = n, "Webhooks: too many new messages in a folder at once, not announced");
                }
                if queued > 0 {
                    self.pending.lock().unwrap().insert(user.to_string());
                    self.wake.notify_one();
                }
            }
            Err(e) => tracing::warn!(error = %e, "Webhooks: could not queue new mail in a folder"),
        }
    }
}

#[cfg(test)]
#[path = "folders_tests.rs"]
mod tests;
