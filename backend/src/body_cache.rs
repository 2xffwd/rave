//! The message body cache: which bodies stay in SQLite, and getting the disk
//! space back from the ones that go.
//!
//! The IMAP server is the store of record. Rave used to keep every body it
//! had fetched (to show it, and for the search index) for ever: most of a
//! user's database. Now:
//!
//! - **Kept:** bodies of mail from the last `BODY_CACHE_DAYS` (by date, 30 by
//!   default) and of mail opened in the last `BODY_CACHE_RECENT_OPEN_DAYS`
//!   (14), so the inbox opens at once and still shows when the IMAP server is
//!   out of reach. `BODY_CACHE_DAYS=all` keeps every body (the old behaviour).
//! - **Dropped:** every other body, once the search index has it
//!   (`messages.indexed`). The deep indexer does not store bodies outside the
//!   policy in the first place; [`prune`] drops those that aged out (and the
//!   ones cached before this), a batch at a time. Snippets, attachment
//!   metadata and the colour scheme stay; the HTML, the plain text, the raw
//!   headers and the inline images go.
//! - **Opening** a message whose body is not cached fetches it from IMAP (the
//!   same path as before it was ever cached) and caches it again: it was just
//!   opened, so the policy keeps it.
//!
//! **Disk space.** SQLite does not give freed pages back to the file system
//! by itself. A database created now uses `auto_vacuum=INCREMENTAL` and gets
//! its free pages back after each pruning ([`maintain`],
//! `PRAGMA incremental_vacuum`). An older database (`auto_vacuum=NONE`) needs
//! one full `VACUUM` to switch: it rewrites the whole file, needs free disk
//! space of about twice the database's live size (the copy, then the WAL) and
//! blocks writes while it runs. It is done once, in the background, during
//! the quiet hours (`BODY_CACHE_VACUUM_HOURS`, server local time) when there
//! is enough free space and at least a quarter of the file is free pages; or
//! at once from Settings → Account → Status → Reclaim space ([`reclaim`]).

use std::path::{Path, PathBuf};
use std::sync::{Arc, LazyLock, OnceLock};
use std::time::Duration;

use dashmap::DashMap;
use rusqlite::{params, Connection, OptionalExtension};
use serde::Serialize;

use crate::db;

/// What the cache keeps.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct Policy {
    /// Bodies of mail at most this many days old; `None`: every body.
    pub recent_days: Option<u32>,
    /// Bodies of mail opened in the last this many days.
    pub open_days: u32,
    /// Quiet hours for the one-time VACUUM: from (inclusive) to (exclusive),
    /// server local time.
    #[serde(skip)]
    pub vacuum_hours: (u32, u32),
}

impl Default for Policy {
    fn default() -> Self {
        Policy { recent_days: Some(30), open_days: 14, vacuum_hours: (2, 5) }
    }
}

const DAY: i64 = 24 * 3600;

impl Policy {
    /// From the configuration (`BODY_CACHE_DAYS`, `BODY_CACHE_RECENT_OPEN_DAYS`,
    /// `BODY_CACHE_VACUUM_HOURS`); a value that does not parse keeps the default.
    pub fn from_config(config: &crate::config::AppConfig) -> Self {
        let d = Policy::default();
        let days = config.body_cache_days.trim().to_ascii_lowercase();
        let recent_days = match days.as_str() {
            "all" | "forever" => None,
            s => match s.parse::<u32>() {
                Ok(n) => Some(n),
                Err(_) => {
                    tracing::warn!(value = %config.body_cache_days, "BODY_CACHE_DAYS is not a number or \"all\"; using 30");
                    d.recent_days
                }
            },
        };
        let vacuum_hours = parse_hours(&config.body_cache_vacuum_hours).unwrap_or_else(|| {
            tracing::warn!(value = %config.body_cache_vacuum_hours, "BODY_CACHE_VACUUM_HOURS is not like 2-5; using 2-5");
            d.vacuum_hours
        });
        Policy { recent_days, open_days: config.body_cache_recent_open_days, vacuum_hours }
    }

    /// Every body is kept (nothing is pruned).
    pub fn keeps_all(&self) -> bool {
        self.recent_days.is_none()
    }

    /// Mail dated before this is not kept for its date.
    fn date_cutoff(&self, now: i64) -> i64 {
        self.recent_days.map_or(i64::MIN, |d| now - i64::from(d) * DAY)
    }

    /// Mail opened before this is not kept for being opened.
    fn open_cutoff(&self, now: i64) -> i64 {
        now - i64::from(self.open_days) * DAY
    }

    /// Whether the body of a message of this date, last opened at `opened_at`
    /// (0: not opened), stays cached.
    pub fn keeps(&self, date_epoch: i64, opened_at: i64, now: i64) -> bool {
        self.keeps_all() || date_epoch >= self.date_cutoff(now) || (opened_at > 0 && opened_at >= self.open_cutoff(now))
    }
}

/// `"2-5"` → (2, 5); hours 0–24, from ≠ to (a range may wrap midnight: `23-4`).
fn parse_hours(s: &str) -> Option<(u32, u32)> {
    let (a, b) = s.trim().split_once('-')?;
    let (a, b) = (a.trim().parse::<u32>().ok()?, b.trim().parse::<u32>().ok()?);
    (a <= 24 && b <= 24 && a != b).then_some((a % 24, b % 24))
}

fn in_hours((from, to): (u32, u32), hour: u32) -> bool {
    if from < to { (from..to).contains(&hour) } else { hour >= from || hour < to }
}

static POLICY: OnceLock<Policy> = OnceLock::new();

/// Set the policy from the configuration (at startup).
pub fn init(config: &crate::config::AppConfig) {
    let p = Policy::from_config(config);
    let _ = POLICY.set(p);
    tracing::info!(recent_days = ?p.recent_days, open_days = p.open_days, "Body cache policy");
}

/// The policy in force (the default when not set up, as in tests).
pub fn policy() -> Policy {
    POLICY.get().copied().unwrap_or_default()
}

pub fn now() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs() as i64)
}

/// Note that a message was opened (it is then kept for `open_days`). Written
/// at most once an hour per message.
pub fn touch(conn: &Connection, folder: &str, uid: u32, now: i64) -> Result<(), String> {
    conn.execute(
        "UPDATE messages SET body_opened_at = ?1 WHERE folder = ?2 AND uid = ?3 AND body_opened_at < ?1 - 3600",
        params![now, folder, uid],
    )
    .map(|_| ())
    .map_err(|e| format!("Failed to note the message as opened: {e}"))
}

/// Drop up to `limit` cached bodies that the policy no longer keeps and that
/// are in the search index. Returns how many were dropped. A body without a
/// list preview gets one first (it cannot be made later). Nothing is dropped
/// while a search index rebuild has still to read the cached bodies.
pub fn prune(conn: &Connection, policy: &Policy, now: i64, limit: u32) -> Result<usize, String> {
    if policy.keeps_all() {
        return Ok(0);
    }
    let rows: Vec<(i64, bool)> = {
        let mut stmt = conn
            .prepare_cached(
                "SELECT rowid, snippet = '' FROM messages INDEXED BY idx_messages_body_cached
                 WHERE body_cached = 1 AND date_epoch < ?1 AND indexed = 1 AND body_opened_at < ?2
                   AND NOT EXISTS (SELECT 1 FROM search_rebuild)
                 LIMIT ?3",
            )
            .map_err(|e| format!("Failed to prepare the body cache prune: {e}"))?;
        stmt.query_map(params![policy.date_cutoff(now), policy.open_cutoff(now), limit], |r| Ok((r.get(0)?, r.get(1)?)))
            .and_then(|rows| rows.collect())
            .map_err(|e| format!("Failed to read bodies to drop: {e}"))?
    };
    if rows.is_empty() {
        return Ok(0);
    }
    let tx = crate::db::write_tx(conn).map_err(|e| format!("Failed to begin: {e}"))?;
    for (rowid, no_snippet) in &rows {
        if *no_snippet {
            let body: Option<(Option<String>, Option<String>)> = tx
                .query_row("SELECT body_text, body_html FROM messages WHERE rowid = ?1", [rowid], |r| Ok((r.get(0)?, r.get(1)?)))
                .optional()
                .map_err(|e| format!("Failed to read a body: {e}"))?;
            if let Some((text, html)) = body {
                let snippet = crate::snippet::make_snippet(text.as_deref(), html.as_deref());
                tx.execute("UPDATE messages SET snippet = ?1 WHERE rowid = ?2", params![snippet, rowid])
                    .map_err(|e| format!("Failed to set a preview: {e}"))?;
            }
        }
        // inline_key NULL lets the V056 trigger drop inline images no other
        // cached message uses.
        tx.execute(
            "UPDATE messages SET body_cached = 0, body_html = NULL, body_text = NULL, raw_headers = NULL, inline_key = NULL
             WHERE rowid = ?1",
            [rowid],
        )
        .map_err(|e| format!("Failed to drop a body: {e}"))?;
    }
    tx.commit().map_err(|e| format!("Failed to commit the prune: {e}"))?;
    Ok(rows.len())
}

/// The cache as Settings → Status shows it.
#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct CacheStats {
    /// Bytes of cached bodies (HTML, text, raw headers) and inline images.
    pub bodies_bytes: u64,
    /// Bytes of free pages in the database file: what reclaiming gives back.
    pub reclaimable_bytes: u64,
    /// The database's auto_vacuum mode: "none", "full" or "incremental".
    pub auto_vacuum: &'static str,
    /// Messages whose body the search index still needs (fetched by the deep indexer).
    pub to_index: u64,
}

pub fn stats(conn: &Connection) -> Result<CacheStats, String> {
    let e = |e: rusqlite::Error| format!("Failed to read the body cache size: {e}");
    // octet_length does not read the text itself.
    let bodies: i64 = conn
        .query_row(
            "SELECT COALESCE(SUM(COALESCE(octet_length(body_html), 0) + COALESCE(octet_length(body_text), 0)
                                + COALESCE(octet_length(raw_headers), 0)), 0)
             FROM messages INDEXED BY idx_messages_body_cached WHERE body_cached = 1",
            [],
            |r| r.get(0),
        )
        .map_err(e)?;
    let inline: i64 = conn
        .query_row("SELECT COALESCE(SUM(length(data)), 0) FROM inline_parts", [], |r| r.get(0))
        .map_err(e)?;
    let (free, page_size, mode) = pages(conn)?;
    let to_index: i64 = conn
        .query_row(
            &format!(
                "SELECT COUNT(*) FROM messages WHERE indexed = 0 AND index_failures < 3 AND {}",
                crate::folder_kind::sql_not_excluded(conn, "folder")
            ),
            [],
            |r| r.get(0),
        )
        .map_err(e)?;
    Ok(CacheStats {
        bodies_bytes: (bodies + inline).max(0) as u64,
        reclaimable_bytes: free * page_size,
        auto_vacuum: match mode {
            1 => "full",
            2 => "incremental",
            _ => "none",
        },
        to_index: to_index.max(0) as u64,
    })
}

/// (free pages, page size, auto_vacuum mode).
fn pages(conn: &Connection) -> Result<(u64, u64, i64), String> {
    let get = |pragma: &str| -> Result<i64, String> {
        conn.query_row(&format!("PRAGMA {pragma}"), [], |r| r.get(0)).map_err(|e| format!("PRAGMA {pragma}: {e}"))
    };
    Ok((get("freelist_count")?.max(0) as u64, get("page_size")?.max(0) as u64, get("auto_vacuum")?))
}

/// Free pages given back per maintenance run with incremental auto_vacuum
/// (256 MiB at 4 KiB pages): each is a page moved through the WAL.
const INCREMENTAL_PAGES: u64 = 65_536;
/// Bodies dropped per transaction.
const PRUNE_BATCH: u32 = 500;
/// How long one user's pruning may take per run.
const PRUNE_BUDGET: Duration = Duration::from_secs(60);
/// The one-time VACUUM is worth it from this many free bytes and this share of the file.
const VACUUM_MIN_FREE: u64 = 64 * 1024 * 1024;
const VACUUM_MIN_SHARE: f64 = 0.25;

/// The last reclaim of a user's database (since the server started).
#[derive(Debug, Clone, Default, Serialize, PartialEq)]
pub struct ReclaimState {
    pub running: bool,
    /// When the last one finished (Unix seconds).
    pub finished_at: Option<i64>,
    /// Bytes the database file shrank by.
    pub freed_bytes: Option<u64>,
    pub error: Option<String>,
}

static RECLAIM: LazyLock<DashMap<String, ReclaimState>> = LazyLock::new(DashMap::new);

pub fn reclaim_state(user_hash: &str) -> Option<ReclaimState> {
    RECLAIM.get(user_hash).map(|s| s.clone())
}

/// Free bytes on the file system holding `path`.
#[cfg(unix)]
fn free_bytes(path: &Path) -> Option<u64> {
    use std::os::unix::ffi::OsStrExt;
    let c = std::ffi::CString::new(path.as_os_str().as_bytes()).ok()?;
    let mut st: libc::statvfs = unsafe { std::mem::zeroed() };
    // SAFETY: `c` is a valid NUL-terminated path and `st` a valid out pointer.
    let rc = unsafe { libc::statvfs(c.as_ptr(), &mut st) };
    (rc == 0).then(|| st.f_bavail as u64 * st.f_frsize as u64)
}

#[cfg(not(unix))]
fn free_bytes(_path: &Path) -> Option<u64> {
    None
}

/// What a full VACUUM of the database needs and gives back.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct VacuumEstimate {
    pub file_bytes: u64,
    pub free_bytes_in_file: u64,
    /// Disk space the VACUUM needs while it runs: the live data twice (the
    /// temporary copy, then the WAL), plus a margin.
    pub needs_bytes: u64,
}

pub fn vacuum_estimate(conn: &Connection) -> Result<VacuumEstimate, String> {
    let (free, page_size, _) = pages(conn)?;
    let count: i64 = conn.query_row("PRAGMA page_count", [], |r| r.get(0)).map_err(|e| format!("PRAGMA page_count: {e}"))?;
    let file = count.max(0) as u64 * page_size;
    let live = file.saturating_sub(free * page_size);
    Ok(VacuumEstimate { file_bytes: file, free_bytes_in_file: free * page_size, needs_bytes: live * 2 + 256 * 1024 * 1024 })
}

/// Whether the disk has room for a VACUUM needing `needs` bytes (the copy goes
/// to the temp directory, the WAL next to the database: both are checked).
fn room_for(db_dir: &Path, needs: u64) -> Result<(), String> {
    let here = free_bytes(db_dir).ok_or("Free disk space unknown")?;
    let tmp = free_bytes(&std::env::temp_dir()).unwrap_or(here);
    let same_fs = free_bytes(&std::env::temp_dir()).is_none_or(|t| t == here);
    let enough = if same_fs { here >= needs } else { here >= needs / 2 && tmp >= needs / 2 };
    if enough {
        Ok(())
    } else {
        Err(format!(
            "Not enough free disk space: needs {} MB, {} MB free",
            needs / (1024 * 1024),
            here.min(tmp) / (1024 * 1024)
        ))
    }
}

/// Rewrite the database with `VACUUM`, switching it to incremental
/// auto_vacuum. On a connection of its own: the pool's keep temporary data
/// in memory, and the VACUUM's copy of the database must go to a file.
fn full_vacuum(db_path: &Path) -> Result<u64, String> {
    let before = std::fs::metadata(db_path).map(|m| m.len()).unwrap_or(0);
    let conn = Connection::open(db_path).map_err(|e| format!("Failed to open the database: {e}"))?;
    conn.busy_timeout(Duration::from_secs(60)).map_err(|e| e.to_string())?;
    conn.execute_batch(
        "PRAGMA journal_mode=WAL; PRAGMA synchronous=FULL; PRAGMA temp_store=FILE;
         PRAGMA auto_vacuum=INCREMENTAL; VACUUM; PRAGMA wal_checkpoint(TRUNCATE);",
    )
    .map_err(|e| format!("VACUUM failed: {e}"))?;
    let after = std::fs::metadata(db_path).map(|m| m.len()).unwrap_or(before);
    Ok(before.saturating_sub(after))
}

/// Give free pages back with incremental auto_vacuum: up to `pages`
/// (`None`: all), then truncate the WAL the moved pages went through.
fn incremental(conn: &Connection, pages: Option<u64>) -> Result<(), String> {
    let sql = match pages {
        Some(n) => format!("PRAGMA incremental_vacuum({n})"),
        None => "PRAGMA incremental_vacuum".to_string(),
    };
    // The pragma returns a row per step; run it to the end.
    let mut stmt = conn.prepare(&sql).map_err(|e| format!("incremental_vacuum: {e}"))?;
    let mut rows = stmt.query([]).map_err(|e| format!("incremental_vacuum: {e}"))?;
    while rows.next().map_err(|e| format!("incremental_vacuum: {e}"))?.is_some() {}
    drop(rows);
    conn.query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |_| Ok(()))
        .map_err(|e| format!("wal_checkpoint: {e}"))
}

fn db_path(data_dir: &str, user_hash: &str) -> PathBuf {
    Path::new(data_dir).join(user_hash).join("db.sqlite")
}

/// Why a reclaim cannot start now.
#[derive(Debug, PartialEq)]
pub enum ReclaimRefused {
    Running,
    NoRoom(String),
}

/// Reclaim free space now (Settings → Status → Reclaim space): the full
/// VACUUM once (when the disk has room), else the incremental one. Runs in the
/// background; see [`reclaim_state`].
pub async fn reclaim(db_pool_manager: Arc<db::pool::DbPoolManager>, data_dir: String, user_hash: String) -> Result<VacuumEstimate, ReclaimRefused> {
    if RECLAIM.get(&user_hash).is_some_and(|s| s.running) {
        return Err(ReclaimRefused::Running);
    }
    let path = db_path(&data_dir, &user_hash);
    let (estimate, mode) = db::pool::with_user_db(&db_pool_manager, &user_hash, |c| Ok((vacuum_estimate(c)?, pages(c)?.2)))
        .await
        .map_err(ReclaimRefused::NoRoom)?;
    if mode != 2 {
        room_for(path.parent().unwrap_or(Path::new(".")), estimate.needs_bytes).map_err(ReclaimRefused::NoRoom)?;
    }
    RECLAIM.insert(user_hash.clone(), ReclaimState { running: true, ..Default::default() });
    tokio::spawn(async move {
        let result = run_reclaim(&db_pool_manager, &path, &user_hash, mode, None).await;
        finish(&user_hash, result);
    });
    Ok(estimate)
}

async fn run_reclaim(
    db_pool_manager: &db::pool::DbPoolManager,
    path: &Path,
    user_hash: &str,
    mode: i64,
    pages: Option<u64>,
) -> Result<u64, String> {
    let before = std::fs::metadata(path).map(|m| m.len()).unwrap_or(0);
    let started = std::time::Instant::now();
    let freed = if mode == 2 {
        db::pool::with_user_db(db_pool_manager, user_hash, move |c| incremental(c, pages)).await?;
        before.saturating_sub(std::fs::metadata(path).map(|m| m.len()).unwrap_or(before))
    } else {
        tracing::info!(file_mb = before / (1024 * 1024), "Body cache: VACUUM started (switching to incremental auto_vacuum)");
        let p = path.to_path_buf();
        tokio::task::spawn_blocking(move || full_vacuum(&p)).await.map_err(|e| format!("VACUUM task failed: {e}"))??
    };
    tracing::info!(
        freed_mb = freed / (1024 * 1024),
        elapsed_s = started.elapsed().as_secs(),
        full = mode != 2,
        "Body cache: disk space reclaimed"
    );
    Ok(freed)
}

fn finish(user_hash: &str, result: Result<u64, String>) {
    let state = match result {
        Ok(freed) => ReclaimState { running: false, finished_at: Some(now()), freed_bytes: Some(freed), error: None },
        Err(e) => {
            tracing::warn!(error = %e, "Body cache: reclaiming disk space failed");
            ReclaimState { running: false, finished_at: Some(now()), freed_bytes: None, error: Some(e) }
        }
    };
    RECLAIM.insert(user_hash.to_string(), state);
}

/// One maintenance run for a user: drop bodies the policy no longer keeps,
/// then give free pages back (incremental), or do the one-time VACUUM when
/// it is the quiet hours and the disk has room. Returns bodies dropped.
pub async fn maintain(db_pool_manager: &db::pool::DbPoolManager, data_dir: &str, user_hash: &str, policy: Policy, hour: u32) -> usize {
    let started = std::time::Instant::now();
    let mut dropped = 0usize;
    while started.elapsed() < PRUNE_BUDGET {
        let n = match db::pool::with_user_db(db_pool_manager, user_hash, move |c| prune(c, &policy, now(), PRUNE_BATCH)).await {
            Ok(n) => n,
            Err(e) => {
                tracing::debug!(error = %e, "Body cache: pruning failed");
                break;
            }
        };
        dropped += n;
        if n < PRUNE_BATCH as usize {
            break;
        }
    }
    if dropped > 0 {
        tracing::info!(dropped, elapsed_ms = started.elapsed().as_millis() as u64, "Body cache: dropped bodies of old mail (they are in the search index)");
    }
    if RECLAIM.get(user_hash).is_some_and(|s| s.running) {
        return dropped;
    }
    let Ok((estimate, mode)) = db::pool::with_user_db(db_pool_manager, user_hash, |c| Ok((vacuum_estimate(c)?, pages(c)?.2))).await else {
        return dropped;
    };
    let path = db_path(data_dir, user_hash);
    if mode == 2 {
        if estimate.free_bytes_in_file > 0 {
            RECLAIM.insert(user_hash.to_string(), ReclaimState { running: true, ..reclaim_state(user_hash).unwrap_or_default() });
            let result = run_reclaim(db_pool_manager, &path, user_hash, mode, Some(INCREMENTAL_PAGES)).await;
            finish(user_hash, result);
        }
        return dropped;
    }
    let worth_it = estimate.free_bytes_in_file >= VACUUM_MIN_FREE
        && estimate.free_bytes_in_file as f64 >= estimate.file_bytes as f64 * VACUUM_MIN_SHARE;
    if !worth_it || !in_hours(policy.vacuum_hours, hour) {
        return dropped;
    }
    if let Err(e) = room_for(path.parent().unwrap_or(Path::new(".")), estimate.needs_bytes) {
        tracing::info!(reason = %e, "Body cache: one-time VACUUM put off");
        return dropped;
    }
    RECLAIM.insert(user_hash.to_string(), ReclaimState { running: true, ..Default::default() });
    let result = run_reclaim(db_pool_manager, &path, user_hash, mode, None).await;
    finish(user_hash, result);
    dropped
}

/// Every 10 minutes (the first two minutes after startup), maintain every
/// user's body cache, one user at a time.
pub fn spawn_maintenance(db_pool_manager: Arc<db::pool::DbPoolManager>, data_dir: String) {
    let policy = policy();
    tokio::spawn(async move {
        tokio::time::sleep(Duration::from_secs(120)).await;
        let mut interval = tokio::time::interval(Duration::from_secs(600));
        loop {
            interval.tick().await;
            for user in db::pool::users_with_db(&data_dir) {
                let hour = chrono::Timelike::hour(&chrono::Local::now());
                maintain(&db_pool_manager, &data_dir, &user, policy, hour).await;
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::messages::{cache_message_body, upsert_message, CacheMessageBodyParams, UpsertMessageParams};
    use crate::db::pool::open_test_db;

    const NOW: i64 = 1_800_000_000;

    fn insert(conn: &Connection, uid: u32, age_days: i64, opened_days_ago: Option<i64>, indexed: bool) {
        conn.execute("INSERT OR IGNORE INTO folders (name) VALUES ('INBOX')", []).unwrap();
        let date_epoch = NOW - age_days * DAY;
        upsert_message(conn, "INBOX", uid, UpsertMessageParams { message_id: None, in_reply_to: None, references_header: None, subject: "s", from_address: "a@example.com", from_name: "", to_json: "[]", cc_json: "[]", date: "", date_epoch, flags_csv: "", size: 1, has_attachments: false, snippet: "", reaction: None }).unwrap();
        cache_message_body(conn, "INBOX", uid, CacheMessageBodyParams { html: Some("<p>Hello there</p>"), text: Some("Hello there"), attachments_json: Some("[]"), raw_headers: Some("From: a@example.com"), inline_key: Some(""), ..Default::default() }).unwrap();
        conn.execute("UPDATE messages SET indexed = ?1, body_opened_at = ?2 WHERE uid = ?3", params![indexed, opened_days_ago.map_or(0, |d| NOW - d * DAY), uid]).unwrap();
    }

    fn cached(conn: &Connection, uid: u32) -> bool {
        conn.query_row("SELECT body_cached = 1 AND body_html IS NOT NULL FROM messages WHERE uid = ?1", [uid], |r| r.get(0)).unwrap()
    }

    #[test]
    fn policy_keeps_recent_and_recently_opened_mail() {
        let p = Policy::default();
        assert!(p.keeps(NOW - 29 * DAY, 0, NOW));
        assert!(!p.keeps(NOW - 31 * DAY, 0, NOW));
        assert!(p.keeps(NOW - 400 * DAY, NOW - 13 * DAY, NOW));
        assert!(!p.keeps(NOW - 400 * DAY, NOW - 15 * DAY, NOW));
        let all = Policy { recent_days: None, ..p };
        assert!(all.keeps(0, 0, NOW));
    }

    #[test]
    fn prune_drops_only_indexed_bodies_outside_the_policy() {
        let conn = open_test_db();
        insert(&conn, 1, 2, None, true); // recent: kept
        insert(&conn, 2, 90, None, true); // old: dropped
        insert(&conn, 3, 90, Some(3), true); // old, opened lately: kept
        insert(&conn, 4, 90, None, false); // old, not in the index yet: kept
        insert(&conn, 5, 90, Some(20), true); // opened long ago: dropped
        assert_eq!(prune(&conn, &Policy::default(), NOW, 100).unwrap(), 2);
        assert_eq!([1, 2, 3, 4, 5].map(|u| cached(&conn, u)), [true, false, true, true, false]);
        // What stays: the preview, the attachment list; still indexed.
        let (snippet, att, indexed, headers): (String, Option<String>, bool, Option<String>) = conn
            .query_row("SELECT snippet, attachments_json, indexed, raw_headers FROM messages WHERE uid = 2", [], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))
            .unwrap();
        assert_eq!((snippet.as_str(), att.as_deref(), indexed, headers), ("Hello there", Some("[]"), true, None));
        // Nothing left to do.
        assert_eq!(prune(&conn, &Policy::default(), NOW, 100).unwrap(), 0);
        // Keeping everything prunes nothing.
        insert(&conn, 6, 900, None, true);
        assert_eq!(prune(&conn, &Policy { recent_days: None, ..Policy::default() }, NOW, 100).unwrap(), 0);
    }

    #[test]
    fn prune_fills_in_a_missing_preview_first() {
        let conn = open_test_db();
        insert(&conn, 1, 90, None, true);
        conn.execute("UPDATE messages SET snippet = ''", []).unwrap();
        prune(&conn, &Policy::default(), NOW, 10).unwrap();
        let snippet: String = conn.query_row("SELECT snippet FROM messages WHERE uid = 1", [], |r| r.get(0)).unwrap();
        assert_eq!(snippet, "Hello there");
    }

    #[test]
    fn prune_drops_inline_images_no_cached_message_uses() {
        let conn = open_test_db();
        insert(&conn, 1, 90, None, true);
        insert(&conn, 2, 1, None, true);
        let part = crate::db::inline_parts::InlinePart { part: 0, content_id: "c".into(), content_type: "image/png".into(), filename: None, data: vec![1, 2, 3] };
        for uid in [1, 2] {
            cache_message_body(&conn, "INBOX", uid, CacheMessageBodyParams { html: Some("<img src=cid:c>"), text: None, attachments_json: Some("[]"), inline_key: Some("k1"), inline_parts: std::slice::from_ref(&part), ..Default::default() }).unwrap();
        }
        conn.execute("UPDATE messages SET indexed = 1", []).unwrap();
        let parts = |c: &Connection| -> i64 { c.query_row("SELECT COUNT(*) FROM inline_parts", [], |r| r.get(0)).unwrap() };
        prune(&conn, &Policy::default(), NOW, 10).unwrap();
        assert_eq!(parts(&conn), 1, "still used by the recent message");
        conn.execute("UPDATE messages SET date_epoch = 0", []).unwrap();
        prune(&conn, &Policy::default(), NOW, 10).unwrap();
        assert_eq!(parts(&conn), 0);
    }

    #[test]
    fn prune_uses_the_cached_bodies_index() {
        let conn = open_test_db();
        let plan: Vec<String> = conn
            .prepare("EXPLAIN QUERY PLAN SELECT rowid FROM messages INDEXED BY idx_messages_body_cached WHERE body_cached = 1 AND date_epoch < 5 AND indexed = 1 AND body_opened_at < 5 LIMIT 5")
            .unwrap()
            .query_map([], |r| r.get::<_, String>(3))
            .unwrap()
            .map(|r| r.unwrap())
            .collect();
        assert!(plan.iter().any(|p| p.contains("idx_messages_body_cached")), "{plan:?}");
    }

    #[test]
    fn stats_count_cached_bodies_and_free_pages() {
        let conn = open_test_db();
        insert(&conn, 1, 1, None, true);
        let s = stats(&conn).unwrap();
        assert_eq!(s.bodies_bytes, ("<p>Hello there</p>".len() + "Hello there".len() + "From: a@example.com".len()) as u64);
        assert_eq!(s.to_index, 0);
    }

    #[test]
    fn hours_parse_and_wrap() {
        assert_eq!(parse_hours("2-5"), Some((2, 5)));
        assert_eq!(parse_hours(" 23 - 4 "), Some((23, 4)));
        assert_eq!(parse_hours("5"), None);
        assert_eq!(parse_hours("3-3"), None);
        assert!(in_hours((2, 5), 2) && in_hours((2, 5), 4) && !in_hours((2, 5), 5));
        assert!(in_hours((23, 4), 23) && in_hours((23, 4), 0) && !in_hours((23, 4), 12));
    }

    /// A database file made before incremental auto_vacuum is switched by the
    /// one-time VACUUM, which gives the free pages back; afterwards they are
    /// given back incrementally.
    #[tokio::test]
    async fn vacuum_switches_to_incremental_and_shrinks_the_file() {
        let dir = tempfile::tempdir().unwrap();
        let user = "ab12";
        std::fs::create_dir_all(dir.path().join(user)).unwrap();
        let path = dir.path().join(user).join("db.sqlite");
        {
            let conn = Connection::open(&path).unwrap();
            conn.execute_batch("PRAGMA journal_mode=WAL; CREATE TABLE t (b BLOB);").unwrap();
            for _ in 0..400 {
                conn.execute("INSERT INTO t VALUES (zeroblob(16384))", []).unwrap();
            }
            conn.execute("DELETE FROM t", []).unwrap();
            conn.execute_batch("PRAGMA wal_checkpoint(TRUNCATE);").unwrap();
        }
        let before = std::fs::metadata(&path).unwrap().len();
        let freed = full_vacuum(&path).unwrap();
        assert!(freed > 5_000_000 && freed <= before, "{freed} of {before}");
        let conn = Connection::open(&path).unwrap();
        assert_eq!(pages(&conn).unwrap().2, 2);
        for _ in 0..100 {
            conn.execute("INSERT INTO t VALUES (zeroblob(16384))", []).unwrap();
        }
        conn.execute("DELETE FROM t", []).unwrap();
        assert!(pages(&conn).unwrap().0 > 0);
        incremental(&conn, None).unwrap();
        assert_eq!(pages(&conn).unwrap().0, 0);
    }
}
