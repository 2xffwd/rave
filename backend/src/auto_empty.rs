//! Empty Trash and Junk automatically: messages that have been in the Trash
//! or the Junk folder longer than the user chose (Off, 7, 14, 30, 60 or 90
//! days, each folder on its own, off unless turned on; `db::auto_empty`) are
//! deleted for good once a day, on any IMAP server.
//!
//! - Which folders: the ones the web app offers to empty
//!   (`folder_kind::emptiable`): the folder marked `\Trash` / `\Junk`, else
//!   one whose whole name is a common one (`Trash`, `Junk`, `Spam`,
//!   `[Gmail]/Trash`, ...) while no folder carries that mark. None found, or
//!   more than one: that folder is skipped (`missing`, `ambiguous`) and the
//!   run says so. INBOX is never one of them, whatever it is called or
//!   marked.
//! - How old: counted from when the message was put in the folder where the
//!   server keeps that for the folder (SAVEDATE, RFC 8514: Dovecot), else
//!   from its received date (INTERNALDATE, the date in the list): there an
//!   old message moved to the Trash today can go at the next run. Older
//!   than N days: its day is before today (UTC) minus N days, so a message
//!   from exactly N days ago stays one more day (by received date one day
//!   more again: servers compare that day in the message's own time zone).
//! - A clock far ahead of the last run and of the newest mail here is taken
//!   to be wrong, and nothing is deleted (`failed`, tried again).
//! - Removal: only the messages found, by UID (`\Deleted` + UID EXPUNGE),
//!   in the same session as the search; never a plain EXPUNGE that would
//!   take other messages marked `\Deleted` with them (a server without
//!   UIDPLUS gets one only while no other message there is marked, else the
//!   folder is skipped as `unsafe`). See `ImapClient::expire_before`.
//! - When: in the user's sync worker after a cycle, when a day has passed
//!   since the last run (an hour, when a folder failed: each folder's
//!   failure is noted and it is tried again), and at the next cycle after a
//!   folder was turned on or shortened. The background watch rings the
//!   worker when it is due, so it also runs without an open Rave window
//!   while the watch holds the login (`realtime::background`); otherwise at
//!   the next sign-in.
//! - Before a folder is turned on or shortened, Settings shows how many
//!   messages would go right away ([`preview`]: the same folders, dates and
//!   cutoff, read-only, EXAMINE) and asks to confirm when any would. The
//!   server takes such a change only with the preview's cutoff day and the
//!   settings it was made from (`routes::auto_empty`), so a page left open
//!   with old settings cannot turn a folder on unseen.
//! - Other accounts (`crate::fetch`): the deletions are recorded like the
//!   sync records mail that vanished, before the cached rows go. Leaving
//!   the Trash is deliberate (`origin::TRASH`, as when the server empties
//!   its Trash itself: `record_vanished`), so "Delete at the source too"
//!   and cleanup at the source treat it as a deletion here on purpose, with
//!   their usual exclusions (mail trashed before mirroring was on, imported
//!   mail). Leaving Junk is not (`origin::SERVER`, also for a Junk folder
//!   with a trash-like name): a false positive must never take the original
//!   at the source with it.

use chrono::{DateTime, Duration, NaiveDate, Utc};
use serde::Serialize;

use crate::db;
use crate::db::auto_empty::{FolderRun, Settings};
use crate::folder_kind::Emptiable;
use crate::imap::client::{ImapClient, ImapCredentials, EXPIRE_UNSAFE};
use crate::realtime::events::{EventBus, MailEvent};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Trash,
    Junk,
}

impl Kind {
    pub fn name(self) -> &'static str {
        match self {
            Kind::Trash => "trash",
            Kind::Junk => "junk",
        }
    }
}

/// Which folder is a kind's.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Resolved {
    Found(String),
    Missing,
    Ambiguous,
}

/// The Trash or Junk folder among `folders` (name, special-use flags).
pub fn resolve(folders: &[(String, String)], kind: Kind) -> Resolved {
    let want = match kind {
        Kind::Trash => Emptiable::Trash,
        Kind::Junk => Emptiable::Spam,
    };
    let found: Vec<&String> = folders
        .iter()
        .map(|(name, _)| name)
        .filter(|name| !name.eq_ignore_ascii_case("INBOX"))
        .filter(|name| crate::folder_kind::emptiable(name, folders) == Some(want))
        .collect();
    match found.as_slice() {
        [] => Resolved::Missing,
        [one] => Resolved::Found((*one).clone()),
        _ => Resolved::Ambiguous,
    }
}

/// The day a message must be older than to go after `days` days.
pub fn cutoff(now: DateTime<Utc>, days: u32) -> NaiveDate {
    (now - Duration::days(i64::from(days))).date_naive()
}

/// A day as the preview gives it and a change sends it back.
pub fn day_text(day: NaiveDate) -> String {
    day.format("%Y-%m-%d").to_string()
}

/// Whether `seen` (a preview's cutoff) is the cutoff of `days` now: today's,
/// or yesterday's for a preview made just before midnight (UTC).
pub fn previewed(seen: Option<&str>, now: DateTime<Utc>, days: u32) -> bool {
    let today = cutoff(now, days);
    seen.is_some_and(|s| s == day_text(today) || s == day_text(today - Duration::days(1)))
}

/// A clock this far ahead of both the last run and the newest mail here is
/// taken to be wrong (a fault, not a year without mail and Rave).
const CLOCK_AHEAD: i64 = 366 * 24 * 60 * 60;

/// Why the clock cannot be trusted to delete by, if it cannot: far ahead of
/// the last run (by the clock then) and of the newest mail here. Not before
/// a first run (nothing to compare with that a sender cannot make up).
fn clock_wrong(now: i64, last_run_at: Option<i64>, newest_mail: Option<i64>) -> Option<String> {
    let known = last_run_at?.max(newest_mail.unwrap_or(0));
    (now - known > CLOCK_AHEAD).then(|| "The server's clock is far ahead of the last run and of the newest mail: nothing was deleted".to_string())
}

fn by(by_save_date: bool) -> String {
    if by_save_date { "saved" } else { "date" }.to_string()
}

/// One folder in a preview: how many messages would go now.
#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct FolderPreview {
    pub kind: &'static str,
    pub days: u32,
    pub folder: Option<String>,
    /// `ok`, `missing`, `ambiguous` or `failed` (see `error`).
    pub status: &'static str,
    pub count: u32,
    /// `saved` or `date` (see [`FolderRun::by`]).
    pub by: Option<String>,
    pub error: Option<String>,
    /// The cutoff day (YYYY-MM-DD), sent back when saving the change.
    pub cutoff: String,
}

async fn folder_list(dbm: &db::pool::DbPoolManager, user_hash: &str) -> Result<Vec<(String, String)>, String> {
    db::pool::with_user_db(dbm, user_hash, |conn| {
        let mut stmt = conn.prepare("SELECT name, flags FROM folders").map_err(|e| e.to_string())?;
        let rows = stmt.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))).map_err(|e| e.to_string())?;
        rows.collect::<Result<Vec<_>, _>>().map_err(|e| e.to_string())
    })
    .await
}

/// How many messages in each of the folders given a period would go now
/// with it: the same folders, dates and cutoff as the daily job, read-only.
pub async fn preview(
    imap: &dyn ImapClient,
    creds: &ImapCredentials,
    dbm: &db::pool::DbPoolManager,
    user_hash: &str,
    periods: &[(Kind, u32)],
    now: DateTime<Utc>,
) -> Result<Vec<FolderPreview>, String> {
    let folders = folder_list(dbm, user_hash).await?;
    let mut out = Vec::new();
    for &(kind, days) in periods {
        let mut p = FolderPreview { kind: kind.name(), days, folder: None, status: "ok", count: 0, by: None, error: None, cutoff: day_text(cutoff(now, days)) };
        match resolve(&folders, kind) {
            Resolved::Missing => p.status = "missing",
            Resolved::Ambiguous => p.status = "ambiguous",
            Resolved::Found(folder) => {
                match imap.expire_before(creds, &folder, cutoff(now, days), false).await {
                    Ok(found) => {
                        p.count = found.uids.len() as u32;
                        p.by = Some(by(found.by_save_date));
                    }
                    Err(e) => {
                        p.status = "failed";
                        p.error = Some(e.to_string());
                    }
                }
                p.folder = Some(folder);
            }
        }
        out.push(p);
    }
    Ok(out)
}

/// What the job needs.
pub struct Ctx<'a> {
    pub user_hash: &'a str,
    pub creds: &'a ImapCredentials,
    pub imap_client: &'a dyn ImapClient,
    pub db_pool_manager: &'a db::pool::DbPoolManager,
    pub event_bus: Option<&'a EventBus>,
}

/// Run the daily job if it is due. Returns how many messages went.
pub async fn run_due(ctx: Ctx<'_>) -> usize {
    let now = Utc::now();
    let due = db::pool::with_user_db(ctx.db_pool_manager, ctx.user_hash, move |conn| {
        db::auto_empty::is_due(conn, now.timestamp()).then(|| db::auto_empty::get(conn)).transpose()
    })
    .await;
    match due {
        Ok(Some(settings)) => run(&ctx, &settings, now).await.iter().map(|r| r.removed as usize).sum(),
        Ok(None) => 0,
        Err(e) => {
            tracing::warn!(error = %e, "Empty Trash and Junk: could not read the settings");
            0
        }
    }
}

/// Empty the folders that are on, and note what each run did.
pub async fn run(ctx: &Ctx<'_>, settings: &Settings, now: DateTime<Utc>) -> Vec<FolderRun> {
    let folders = match folder_list(ctx.db_pool_manager, ctx.user_hash).await {
        Ok(f) => f,
        Err(e) => {
            tracing::warn!(error = %e, "Empty Trash and Junk: could not read the folder list");
            return Vec::new();
        }
    };
    let newest = db::pool::with_user_db(ctx.db_pool_manager, ctx.user_hash, |conn| {
        conn.query_row("SELECT MAX(date_epoch) FROM messages WHERE date_epoch > 0", [], |r| r.get::<_, Option<i64>>(0)).map_err(|e| e.to_string())
    })
    .await
    .unwrap_or(None);
    let wrong_clock = clock_wrong(now.timestamp(), settings.last_run_at, newest);
    let mut result = Vec::new();
    for (kind, days) in [(Kind::Trash, settings.trash_days), (Kind::Junk, settings.junk_days)] {
        let Some(days) = days else { continue };
        let run = match &wrong_clock {
            Some(why) => FolderRun { kind: kind.name().into(), folder: None, status: "failed".into(), removed: 0, by: None, error: Some(why.clone()) },
            None => run_folder(ctx, &folders, kind, days, now).await,
        };
        if run.status == "failed" || run.status == "unsafe" {
            tracing::warn!(kind = kind.name(), error = ?run.error, "Empty Trash and Junk: a folder failed, will retry");
        } else if run.removed > 0 {
            tracing::info!(kind = kind.name(), removed = run.removed, "Empty Trash and Junk: old messages deleted");
        }
        result.push(run);
    }
    let stored = result.clone();
    // A clock taken to be wrong does not move the last run into its future.
    let at = if wrong_clock.is_some() { settings.last_run_at.unwrap_or(0) } else { now.timestamp() };
    let used = (settings.trash_days, settings.junk_days);
    if let Err(e) = db::pool::with_user_db(ctx.db_pool_manager, ctx.user_hash, move |conn| db::auto_empty::record_run(conn, at, used, &stored)).await {
        tracing::warn!(error = %e, "Empty Trash and Junk: could not note the run");
    }
    result
}

async fn run_folder(ctx: &Ctx<'_>, folders: &[(String, String)], kind: Kind, days: u32, now: DateTime<Utc>) -> FolderRun {
    let mut run = FolderRun { kind: kind.name().into(), folder: None, status: "ok".into(), removed: 0, by: None, error: None };
    let folder = match resolve(folders, kind) {
        Resolved::Found(f) => f,
        Resolved::Missing => {
            run.status = "missing".into();
            return run;
        }
        Resolved::Ambiguous => {
            run.status = "ambiguous".into();
            return run;
        }
    };
    run.folder = Some(folder.clone());
    let found = match ctx.imap_client.expire_before(ctx.creds, &folder, cutoff(now, days), true).await {
        Ok(found) => found,
        Err(e) => {
            run.status = if e.to_string().contains(EXPIRE_UNSAFE) { "unsafe" } else { "failed" }.into();
            run.error = Some(e.to_string());
            return run;
        }
    };
    run.by = Some(by(found.by_save_date));
    run.removed = found.uids.len() as u32;
    if found.uids.is_empty() {
        return run;
    }
    // Gone on the server; the cache follows (the next sync would too).
    let at = now.timestamp();
    let f = folder.clone();
    let uids = found.uids;
    let n = uids.len() as u64;
    // Their sizes from the cache, read before the rows go.
    let forgotten = db::pool::with_user_db(ctx.db_pool_manager, ctx.user_hash, move |conn| {
        let bytes = crate::internal_stats::cached_bytes(conn, &f, &uids);
        forget(conn, kind, &f, &uids, at).map(|()| bytes)
    })
    .await;
    ctx.db_pool_manager.stats().messages(ctx.user_hash, crate::internal_stats::Key::AutoEmptied, crate::internal_stats::Key::AutoEmptiedBytes, n, *forgotten.as_ref().unwrap_or(&0));
    if let Err(e) = forgotten {
        tracing::warn!(error = %e, "Empty Trash and Junk: the cache was not updated, the next sync will");
    }
    if let Some(bus) = ctx.event_bus {
        bus.publish(ctx.user_hash, MailEvent::FolderUpdated { folder: Some(folder) }).await;
    }
    run
}

/// Drop the messages that went from the cache, recording the deletion of
/// fetched mail first (see the module docs for which origin).
pub fn forget(conn: &rusqlite::Connection, kind: Kind, folder: &str, uids: &[u32], now: i64) -> Result<(), String> {
    let tx = db::write_tx(conn).map_err(|e| format!("Transaction error: {e}"))?;
    db::snooze::cancel_for_uids(&tx, folder, uids)?;
    match kind {
        Kind::Trash => db::fetch_accounts::record_vanished(&tx, folder, uids, now)?,
        Kind::Junk => db::fetch_accounts::record_deleted(&tx, folder, Some(uids), db::fetch_accounts::origin::SERVER, now)?,
    };
    for uid in uids {
        db::messages::delete_message(&tx, folder, *uid)?;
    }
    db::folders::refresh_unread_count(&tx, folder)?;
    tx.commit().map_err(|e| format!("Transaction commit error: {e}"))
}

#[cfg(test)]
#[path = "auto_empty_tests.rs"]
mod tests;
