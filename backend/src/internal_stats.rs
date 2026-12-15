//! Internal stats: a few usage counters per user (mail sent and received,
//! chat messages per network, tasks done, ...), kept only in the user's own
//! database (V150) and never sent anywhere.
//!
//! - Counted as things happen, so a count stays when what it counted is
//!   deleted (Trash emptied, a chat removed from history).
//! - Keys come from a fixed list ([`Key`]), never free text; values are
//!   counts and byte sizes. No content, subjects, names or addresses.
//! - Per calendar month in the user's calendar time zone (UTC without one),
//!   plus a weekday × hour-of-day grid per year for a few series
//!   ([`Series`]): at most 168 rows each.
//! - Cheap: a count is added to memory ([`Counters::add`], no database work);
//!   every [`FLUSH_EVERY`] the counts of each user are written with one
//!   upsert per key in one transaction ([`flush_all`]), and once more at
//!   shutdown. A user being deleted is dropped ([`Counters::forget`]); the
//!   counts go with the database (export, deletion).
//! - `INTERNAL_STATS=false` turns counting off server-wide (what was counted
//!   stays in the databases).
//!
//! Read with [`year`]; nothing shows the counts yet.

use std::collections::{BTreeMap, HashMap};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use chrono::{Datelike, TimeZone, Timelike, Utc};
use rusqlite::{Connection, params};

use crate::db;
use crate::db::pool::DbPoolManager;

/// How often the counts in memory are written to the users' databases.
pub const FLUSH_EVERY: Duration = Duration::from_secs(10);

macro_rules! networks {
    ($($v:ident => $s:literal),* $(,)?) => {
        /// A chat network, from a room's bridge (`matrix::rooms::canonical_network`).
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
        #[cfg_attr(not(feature = "matrix"), allow(dead_code))]
        pub enum Net { $($v,)* Matrix, Other }

        #[cfg_attr(not(feature = "matrix"), allow(dead_code))]
        impl Net {
            /// The network of a room: none is plain Matrix, an unknown one `Other`.
            pub fn of(network: Option<&str>) -> Net {
                match network {
                    None | Some("") | Some("matrix") => Net::Matrix,
                    $(Some($s) => Net::$v,)*
                    Some(_) => Net::Other,
                }
            }
            fn sent(self) -> &'static str {
                match self { $(Net::$v => concat!("chat.sent.", $s),)* Net::Matrix => "chat.sent.matrix", Net::Other => "chat.sent.other" }
            }
            fn received(self) -> &'static str {
                match self { $(Net::$v => concat!("chat.received.", $s),)* Net::Matrix => "chat.received.matrix", Net::Other => "chat.received.other" }
            }
        }
    };
}

networks! {
    Whatsapp => "whatsapp",
    Signal => "signal",
    Telegram => "telegram",
    Facebook => "facebook",
    Instagram => "instagram",
    Gmessages => "gmessages",
    Discord => "discord",
    Slack => "slack",
    Linkedin => "linkedin",
    Twitter => "twitter",
    Bluesky => "bluesky",
}

/// What is counted. Byte keys hold the sum of message or file sizes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Key {
    MailSent,
    MailSentBytes,
    MailSentAttachments,
    MailReplied,
    MailForwarded,
    /// New mail in the inbox (after the first load of the account).
    MailReceived,
    MailReceivedBytes,
    /// Fetched from connected accounts.
    MailFetched,
    MailFetchedBytes,
    /// Brought by "Import the whole account" (Gmail or any IMAP server).
    MailImported,
    MailImportedBytes,
    /// Moved to the Trash or deleted for good outside it, by the user.
    MailDeleted,
    /// Removed by "Empty Trash and Junk automatically".
    AutoEmptied,
    AutoEmptiedBytes,
    /// Removed at connected accounts (cleanup by age, mirrored deletions,
    /// removal of imported mail at the source).
    SourceRemoved,
    SourceRemovedBytes,
    DraftsDiscarded,
    Snoozed,
    FollowUps,
    Unsubscribed,
    FiltersCreated,
    /// Moved, deleted or archived by the user's filter rules in Rave.
    FilterMoved,
    Searches,
    #[cfg_attr(not(feature = "matrix"), allow(dead_code))]
    ChatSent(Net),
    #[cfg_attr(not(feature = "matrix"), allow(dead_code))]
    ChatReceived(Net),
    #[cfg_attr(not(feature = "matrix"), allow(dead_code))]
    ChatReactions,
    #[cfg_attr(not(feature = "matrix"), allow(dead_code))]
    ChatVoice,
    #[cfg_attr(not(feature = "matrix"), allow(dead_code))]
    ChatFiles,
    #[cfg_attr(not(feature = "matrix"), allow(dead_code))]
    ChatRoomsRemoved,
    TasksCreated,
    TasksCompleted,
    TasksCommented,
    CalendarCreated,
    ContactsAdded,
    ContactsMerged,
    FilesUploaded,
    FilesUploadedBytes,
    FilesEdited,
    FilesVersions,
    /// Brought into Files by an import (Google Drive, a Takeout archive).
    FilesImported,
    FilesImportedBytes,
}

impl Key {
    pub fn as_str(self) -> &'static str {
        match self {
            Key::MailSent => "mail.sent",
            Key::MailSentBytes => "mail.sent.bytes",
            Key::MailSentAttachments => "mail.sent.attachments",
            Key::MailReplied => "mail.replied",
            Key::MailForwarded => "mail.forwarded",
            Key::MailReceived => "mail.received",
            Key::MailReceivedBytes => "mail.received.bytes",
            Key::MailFetched => "mail.fetched",
            Key::MailFetchedBytes => "mail.fetched.bytes",
            Key::MailImported => "mail.imported",
            Key::MailImportedBytes => "mail.imported.bytes",
            Key::MailDeleted => "mail.deleted",
            Key::AutoEmptied => "mail.auto_emptied",
            Key::AutoEmptiedBytes => "mail.auto_emptied.bytes",
            Key::SourceRemoved => "source.removed",
            Key::SourceRemovedBytes => "source.removed.bytes",
            Key::DraftsDiscarded => "drafts.discarded",
            Key::Snoozed => "mail.snoozed",
            Key::FollowUps => "mail.follow_ups",
            Key::Unsubscribed => "mail.unsubscribed",
            Key::FiltersCreated => "filters.created",
            Key::FilterMoved => "filters.moved",
            Key::Searches => "searches",
            Key::ChatSent(n) => n.sent(),
            Key::ChatReceived(n) => n.received(),
            Key::ChatReactions => "chat.reactions",
            Key::ChatVoice => "chat.voice",
            Key::ChatFiles => "chat.files",
            Key::ChatRoomsRemoved => "chat.rooms_removed",
            Key::TasksCreated => "tasks.created",
            Key::TasksCompleted => "tasks.completed",
            Key::TasksCommented => "tasks.commented",
            Key::CalendarCreated => "calendar.created",
            Key::ContactsAdded => "contacts.added",
            Key::ContactsMerged => "contacts.merged",
            Key::FilesUploaded => "files.uploaded",
            Key::FilesUploadedBytes => "files.uploaded.bytes",
            Key::FilesEdited => "files.edited",
            Key::FilesVersions => "files.versions",
            Key::FilesImported => "files.imported",
            Key::FilesImportedBytes => "files.imported.bytes",
        }
    }
}

/// Series counted per weekday and hour of the day.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Series {
    MailSent,
    #[cfg_attr(not(feature = "matrix"), allow(dead_code))]
    ChatSent,
}

impl Series {
    pub fn as_str(self) -> &'static str {
        match self {
            Series::MailSent => "mail.sent",
            Series::ChatSent => "chat.sent",
        }
    }
}

/// A user's counts not written yet, by UTC hour (seconds / 3600): the month
/// and weekday are the user's, known only at the write.
#[derive(Debug, Default, Clone, PartialEq)]
struct Pending {
    counts: HashMap<(&'static str, i64), u64>,
    hours: HashMap<(&'static str, i64), u64>,
}

/// The counts in memory, per user (held by [`DbPoolManager::stats`]).
pub struct Counters {
    enabled: AtomicBool,
    pending: Mutex<HashMap<String, Pending>>,
}

/// `INTERNAL_STATS`: anything but `false`, `0`, `off` or `no` counts.
fn enabled_by(value: Option<&str>) -> bool {
    !value.is_some_and(|v| matches!(v.trim().to_ascii_lowercase().as_str(), "false" | "0" | "off" | "no"))
}

fn hour_now() -> i64 {
    Utc::now().timestamp().div_euclid(3600)
}

impl Counters {
    pub fn new(enabled: bool) -> Self {
        Self { enabled: AtomicBool::new(enabled), pending: Mutex::new(HashMap::new()) }
    }

    /// On unless `INTERNAL_STATS=false`.
    pub fn from_env() -> Self {
        Self::new(enabled_by(std::env::var("INTERNAL_STATS").ok().as_deref()))
    }

    pub fn enabled(&self) -> bool {
        self.enabled.load(Ordering::Relaxed)
    }

    #[cfg(test)]
    pub fn set_enabled(&self, on: bool) {
        self.enabled.store(on, Ordering::Relaxed);
    }

    fn with(&self, user: &str, f: impl FnOnce(&mut Pending)) {
        if !self.enabled() {
            return;
        }
        let mut pending = self.pending.lock().unwrap_or_else(|e| e.into_inner());
        f(pending.entry(user.to_string()).or_default());
    }

    /// Add `n` to `key` for now (nothing for 0).
    pub fn add(&self, user: &str, key: Key, n: u64) {
        if n > 0 {
            self.add_at(user, key, n, hour_now());
        }
    }

    pub fn bump(&self, user: &str, key: Key) {
        self.add(user, key, 1);
    }

    fn add_at(&self, user: &str, key: Key, n: u64, hour: i64) {
        self.with(user, |p| *p.counts.entry((key.as_str(), hour)).or_default() += n);
    }

    /// Several keys at once, and the hour grid of `series` when given.
    fn add_many(&self, user: &str, keys: &[(Key, u64)], series: Option<Series>, hour: i64) {
        self.with(user, |p| {
            for &(key, n) in keys.iter().filter(|(_, n)| *n > 0) {
                *p.counts.entry((key.as_str(), hour)).or_default() += n;
            }
            if let Some(s) = series {
                *p.hours.entry((s.as_str(), hour)).or_default() += 1;
            }
        });
    }

    /// A message sent: its size, attachments, and whether it answered or
    /// passed on another one.
    pub fn mail_sent(&self, user: &str, bytes: u64, attachments: u64, reply: bool, forward: bool) {
        self.mail_sent_at(user, bytes, attachments, reply, forward, hour_now());
    }

    /// [`Counters::mail_sent`] for a message as it was sent: about its size
    /// (bodies, attachments, a signed or encrypted body), its attachments
    /// (not inline images), a reply when it has In-Reply-To, a forward when
    /// its subject starts with `Fwd:`/`Fw:` or it carries a message.
    pub fn sent_message(&self, user: &str, m: &crate::smtp::types::SendableMessage) {
        let pgp = m.pgp.as_ref().map_or(0, |p| {
            p.ciphertext.as_ref().map_or(0, String::len) + p.signature.as_ref().map_or(0, String::len) + p.signed_part.as_ref().map_or(0, String::len)
        });
        let bytes = m.text_body.len() + m.html_body.as_ref().map_or(0, String::len) + m.attachments.iter().map(|a| a.data.len()).sum::<usize>() + pgp;
        let attachments = m.attachments.iter().filter(|a| a.content_id.is_none()).count() as u64;
        let reply = m.in_reply_to.as_deref().is_some_and(|r| !r.trim().is_empty());
        let subject = m.subject.trim_start().to_ascii_lowercase();
        let forward = !reply
            && (subject.starts_with("fwd:") || subject.starts_with("fw:") || m.attachments.iter().any(|a| a.content_type.eq_ignore_ascii_case("message/rfc822")));
        self.mail_sent(user, bytes as u64, attachments, reply, forward);
    }

    fn mail_sent_at(&self, user: &str, bytes: u64, attachments: u64, reply: bool, forward: bool, hour: i64) {
        let keys = [
            (Key::MailSent, 1),
            (Key::MailSentBytes, bytes),
            (Key::MailSentAttachments, attachments),
            (Key::MailReplied, u64::from(reply)),
            (Key::MailForwarded, u64::from(forward)),
        ];
        self.add_many(user, &keys, Some(Series::MailSent), hour);
    }

    /// `count` messages of `bytes` in all, under a count key and its bytes key.
    pub fn messages(&self, user: &str, count: Key, bytes_key: Key, n: u64, bytes: u64) {
        self.add_many(user, &[(count, n), (bytes_key, bytes)], None, hour_now());
    }

    /// A chat message seen in the user's sync: theirs (sent from Rave or
    /// another device) or someone else's, by network. `content` is the
    /// event's content, read for its kind only (a voice message, a file).
    #[cfg_attr(not(feature = "matrix"), allow(dead_code))]
    pub fn chat_message(&self, user: &str, network: Option<&str>, own: bool, content: &serde_json::Value) {
        let net = Net::of(network);
        if !own {
            self.bump(user, Key::ChatReceived(net));
            return;
        }
        let msgtype = content["msgtype"].as_str().unwrap_or_default();
        let voice = msgtype == "m.audio" && (content.get("org.matrix.msc3245.voice").is_some() || content.get("org.matrix.msc2516.voice").is_some());
        let file = matches!(msgtype, "m.image" | "m.file" | "m.video" | "m.audio") && !voice;
        let keys = [(Key::ChatSent(net), 1), (Key::ChatVoice, u64::from(voice)), (Key::ChatFiles, u64::from(file))];
        self.add_many(user, &keys, Some(Series::ChatSent), hour_now());
    }

    /// A file uploaded to Files: a new one with its size, or a new version
    /// of one already there.
    pub fn file_uploaded(&self, user: &str, bytes: u64, new: bool) {
        if new {
            self.messages(user, Key::FilesUploaded, Key::FilesUploadedBytes, 1, bytes);
        } else {
            self.file_changed(user, true);
        }
    }

    /// A file's content changed in Files: saved from an editor, or a new
    /// version uploaded (`new_version`).
    pub fn file_changed(&self, user: &str, new_version: bool) {
        self.add_many(user, &[(Key::FilesEdited, u64::from(!new_version)), (Key::FilesVersions, u64::from(new_version))], None, hour_now());
    }

    /// `n` messages the user took out of `from`: moved to `to` (counted as
    /// deleted when that is the Trash), or with `to` none deleted for good
    /// (counted outside the Trash: in it they were counted on the way in).
    pub fn removed(&self, conn: &Connection, user: &str, from: &str, to: Option<&str>, n: u64) {
        if n == 0 || !self.enabled() {
            return;
        }
        let trash = crate::routes::filters::trash_folder(conn);
        if to.map_or(from != trash, |to| to == trash && from != trash) {
            self.add(user, Key::MailDeleted, n);
        }
    }

    /// Drop what is pending for a user being deleted.
    pub fn forget(&self, user: &str) {
        self.pending.lock().unwrap_or_else(|e| e.into_inner()).remove(user);
    }

    fn take(&self, user: &str) -> Option<Pending> {
        self.pending.lock().unwrap_or_else(|e| e.into_inner()).remove(user)
    }

    fn take_all(&self) -> Vec<(String, Pending)> {
        self.pending.lock().unwrap_or_else(|e| e.into_inner()).drain().collect()
    }

    #[cfg(test)]
    fn pending_for(&self, user: &str) -> Option<Pending> {
        self.pending.lock().unwrap().get(user).cloned()
    }

    /// What is pending for `key` (all hours), for tests of the places that count.
    #[cfg(test)]
    pub fn pending(&self, user: &str, key: Key) -> u64 {
        self.pending_for(user).map_or(0, |p| p.counts.iter().filter(|((k, _), _)| *k == key.as_str()).map(|(_, n)| n).sum())
    }
}

/// Write a user's pending counts (before an export, in tests).
pub async fn flush_user(pool: &DbPoolManager, user: &str) {
    if let Some(p) = pool.stats().take(user) {
        write_pending(pool, user, p).await;
    }
}

/// Write every user's pending counts.
pub async fn flush_all(pool: &DbPoolManager) {
    for (user, p) in pool.stats().take_all() {
        write_pending(pool, &user, p).await;
    }
}

async fn write_pending(pool: &DbPoolManager, user: &str, p: Pending) {
    // Never a database made for counts, nor one closed or being removed.
    if !pool.has_user_db(user) || pool.gate().is_closed(user) {
        return;
    }
    if let Err(e) = db::pool::with_user_db(pool, user, move |c| write(c, &p)).await {
        tracing::warn!(error = %e, "Internal stats: counts not written");
    }
}

/// Every [`FLUSH_EVERY`] write what was counted.
pub fn spawn_flusher(pool: Arc<DbPoolManager>) {
    tokio::spawn(async move {
        let mut tick = tokio::time::interval(FLUSH_EVERY);
        tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        loop {
            tick.tick().await;
            flush_all(&pool).await;
        }
    });
}

fn zone(conn: &Connection) -> chrono_tz::Tz {
    db::calendar::saved_time_zone(conn).and_then(|z| z.parse().ok()).unwrap_or(chrono_tz::UTC)
}

/// (year, month, weekday from Monday = 0, hour) of a UTC hour in `tz`.
fn local(tz: chrono_tz::Tz, hour: i64) -> Option<(i32, u32, u32, u32)> {
    let t = Utc.timestamp_opt(hour.checked_mul(3600)?, 0).single()?.with_timezone(&tz);
    Some((t.year(), t.month(), t.weekday().num_days_from_monday(), t.hour()))
}

fn write(conn: &Connection, p: &Pending) -> Result<(), String> {
    let tz = zone(conn);
    let sql = |e: rusqlite::Error| format!("Internal stats: {e}");
    db::write_atomic(conn, |c| {
        {
            let mut up = c
                .prepare_cached(
                    "INSERT INTO internal_stats (year, month, key, value) VALUES (?1, ?2, ?3, ?4)
                     ON CONFLICT (year, month, key) DO UPDATE SET value = value + excluded.value",
                )
                .map_err(sql)?;
            for (&(key, hour), &n) in &p.counts {
                let Some((y, m, _, _)) = local(tz, hour) else { continue };
                up.execute(params![y, m, key, n.min(i64::MAX as u64) as i64]).map_err(sql)?;
            }
        }
        let mut up = c
            .prepare_cached(
                "INSERT INTO internal_stats_hours (year, series, weekday, hour, value) VALUES (?1, ?2, ?3, ?4, ?5)
                 ON CONFLICT (year, series, weekday, hour) DO UPDATE SET value = value + excluded.value",
            )
            .map_err(sql)?;
        for (&(series, hour), &n) in &p.hours {
            let Some((y, _, wd, h)) = local(tz, hour) else { continue };
            up.execute(params![y, series, wd, h, n.min(i64::MAX as u64) as i64]).map_err(sql)?;
        }
        Ok(())
    })
}

/// One year's counts.
#[derive(Debug, Default, Clone, PartialEq, serde::Serialize)]
pub struct Year {
    pub year: i32,
    /// Key → the year's sum.
    pub totals: BTreeMap<String, u64>,
    /// Month (1–12) → key → value.
    pub months: BTreeMap<u32, BTreeMap<String, u64>>,
    /// Series → [weekday from Monday][hour] → count.
    pub hours: BTreeMap<String, [[u64; 24]; 7]>,
}

/// Read a year's counts (what was written; see [`flush_user`]).
#[allow(dead_code)] // read by what shows them, later
pub fn year(conn: &Connection, year: i32) -> Result<Year, String> {
    let sql = |e: rusqlite::Error| format!("Internal stats: {e}");
    let mut out = Year { year, ..Year::default() };
    let mut stmt = conn.prepare("SELECT month, key, value FROM internal_stats WHERE year = ?1").map_err(sql)?;
    let rows = stmt.query_map([year], |r| Ok((r.get::<_, u32>(0)?, r.get::<_, String>(1)?, r.get::<_, i64>(2)?))).map_err(sql)?;
    for row in rows {
        let (month, key, value) = row.map_err(sql)?;
        let value = value.max(0) as u64;
        *out.totals.entry(key.clone()).or_default() += value;
        *out.months.entry(month).or_default().entry(key).or_default() += value;
    }
    let mut stmt = conn.prepare("SELECT series, weekday, hour, value FROM internal_stats_hours WHERE year = ?1").map_err(sql)?;
    let rows = stmt
        .query_map([year], |r| Ok((r.get::<_, String>(0)?, r.get::<_, usize>(1)?, r.get::<_, usize>(2)?, r.get::<_, i64>(3)?)))
        .map_err(sql)?;
    for row in rows {
        let (series, wd, h, value) = row.map_err(sql)?;
        if wd < 7 && h < 24 {
            out.hours.entry(series).or_insert([[0; 24]; 7])[wd][h] += value.max(0) as u64;
        }
    }
    Ok(out)
}

/// The sizes of cached messages in `folder` (for counts of mail removed by
/// UID, read before the rows go).
pub fn cached_bytes(conn: &Connection, folder: &str, uids: &[u32]) -> u64 {
    let Ok(mut stmt) = conn.prepare_cached("SELECT size FROM messages WHERE folder = ?1 AND uid = ?2") else { return 0 };
    uids.iter().filter_map(|uid| stmt.query_row(params![folder, uid], |r| r.get::<_, i64>(0)).ok()).map(|s| s.max(0) as u64).sum()
}

#[cfg(test)]
#[path = "internal_stats_tests.rs"]
mod tests;
