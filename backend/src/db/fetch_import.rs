//! "Import the whole account" (`crate::fetch::import`, V072; any IMAP server
//! folder by folder, `crate::fetch::import_imap`, V146): the job of each
//! account, where it stands in each source folder, the folders chosen, its
//! ledger rows (in `fetch_ledger`, keyed on Gmail's message id, or per
//! source folder and UID), the rolling byte log for the daily download
//! budget, and the marks that keep imported mail quiet.

use std::collections::{HashMap, HashSet};

use rusqlite::{params, Connection, OptionalExtension};

fn err(what: &str) -> impl Fn(rusqlite::Error) -> String + '_ {
    move |e| format!("{what}: {e}")
}

/// Job states.
pub mod state {
    /// Asked for when the account was added; waits for Start (after the estimate).
    pub const OFFERED: &str = "offered";
    pub const RUNNING: &str = "running";
    /// Stopped by the user; Start resumes where it stood.
    pub const STOPPED: &str = "stopped";
    pub const DONE: &str = "done";
    /// Cannot go on (not Gmail, no All Mail, mailbox here full); `last_error` says why.
    pub const ERROR: &str = "error";
}

/// One account's import.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct ImportJob {
    pub account_id: i64,
    pub state: String,
    pub created_at: i64,
    pub started_at: Option<i64>,
    pub finished_at: Option<i64>,
    pub updated_at: i64,
    pub total_estimate: Option<u32>,
    pub bytes_estimate: Option<u64>,
    pub tags_ok: Option<bool>,
    pub wait_until: Option<i64>,
    pub wait_reason: Option<String>,
    pub last_error: Option<String>,
    pub last_error_code: Option<String>,
    /// `None`: Gmail's import (All Mail); [`kind::FOLDERS`]: the chosen
    /// folders of any IMAP server.
    pub kind: Option<String>,
    /// Folders import: the folder here the source's own folders go under.
    pub prefix: Option<String>,
}

/// What an import reads.
pub mod kind {
    /// Every chosen folder of any IMAP server (a Gmail account still uses All Mail).
    pub const FOLDERS: &str = "folders";
}

const JOB_COLUMNS: &str = "account_id, state, created_at, started_at, finished_at, updated_at, total_estimate, bytes_estimate,
     tags_ok, wait_until, wait_reason, last_error, last_error_code, kind, prefix";

fn row_to_job(r: &rusqlite::Row<'_>) -> rusqlite::Result<ImportJob> {
    Ok(ImportJob {
        account_id: r.get(0)?,
        state: r.get(1)?,
        created_at: r.get(2)?,
        started_at: r.get(3)?,
        finished_at: r.get(4)?,
        updated_at: r.get(5)?,
        total_estimate: r.get(6)?,
        bytes_estimate: r.get::<_, Option<i64>>(7)?.map(|b| b.max(0) as u64),
        tags_ok: r.get::<_, Option<i64>>(8)?.map(|v| v != 0),
        wait_until: r.get(9)?,
        wait_reason: r.get(10)?,
        last_error: r.get(11)?,
        last_error_code: r.get(12)?,
        kind: r.get(13)?,
        prefix: r.get(14)?,
    })
}

pub fn get_job(conn: &Connection, account_id: i64) -> Result<Option<ImportJob>, String> {
    conn.query_row(&format!("SELECT {JOB_COLUMNS} FROM import_jobs WHERE account_id = ?1"), [account_id], row_to_job)
        .optional()
        .map_err(err("import job"))
}

/// Every job of the user.
pub fn list_jobs(conn: &Connection) -> Result<Vec<ImportJob>, String> {
    let mut stmt = conn.prepare(&format!("SELECT {JOB_COLUMNS} FROM import_jobs ORDER BY account_id")).map_err(err("import jobs"))?;
    let rows = stmt.query_map([], row_to_job).map_err(err("import jobs"))?;
    rows.collect::<Result<_, _>>().map_err(err("import jobs"))
}

/// Note that the user wants the whole account (state `offered`), unless a job is there.
pub fn offer(conn: &Connection, account_id: i64, now: i64) -> Result<(), String> {
    conn.execute(
        "INSERT OR IGNORE INTO import_jobs (account_id, state, created_at, updated_at) VALUES (?1, ?3, ?2, ?2)",
        params![account_id, now, state::OFFERED],
    )
    .map(|_| ())
    .map_err(err("offer import"))
}

/// Keep the estimate shown before starting.
pub fn set_estimate(conn: &Connection, account_id: i64, total: u32, bytes: u64, now: i64) -> Result<(), String> {
    offer(conn, account_id, now)?;
    conn.execute(
        "UPDATE import_jobs SET total_estimate = ?2, bytes_estimate = ?3, updated_at = ?4 WHERE account_id = ?1",
        params![account_id, total, bytes as i64, now],
    )
    .map(|_| ())
    .map_err(err("import estimate"))
}

/// Start (or resume) the account's import. A finished one starts over from
/// the top (the ledger skips what is here already).
pub fn start(conn: &Connection, account_id: i64, now: i64) -> Result<(), String> {
    crate::db::write_atomic(conn, |conn| start_in(conn, account_id, now))
}

fn start_in(conn: &Connection, account_id: i64, now: i64) -> Result<(), String> {
    offer(conn, account_id, now)?;
    let was_done = get_job(conn, account_id)?.is_some_and(|j| j.state == state::DONE);
    if was_done {
        conn.execute("DELETE FROM import_folders WHERE account_id = ?1", [account_id]).map_err(err("restart import"))?;
        conn.execute("DELETE FROM import_left_out WHERE account_id = ?1", [account_id]).map_err(err("restart import"))?;
    }
    conn.execute(
        "UPDATE import_jobs SET state = 'running', started_at = CASE WHEN ?3 OR started_at IS NULL THEN ?2 ELSE started_at END,
             finished_at = NULL, wait_until = NULL, wait_reason = NULL, last_error = NULL, last_error_code = NULL, updated_at = ?2
         WHERE account_id = ?1",
        params![account_id, now, was_done],
    )
    .map(|_| ())
    .map_err(err("start import"))
}

/// The account of the user's running import, if any.
pub fn running(conn: &Connection) -> Result<Option<i64>, String> {
    conn.query_row("SELECT account_id FROM import_jobs WHERE state = 'running' ORDER BY account_id LIMIT 1", [], |r| r.get(0))
        .optional()
        .map_err(err("running import"))
}

pub fn set_state(conn: &Connection, account_id: i64, state: &str, now: i64) -> Result<(), String> {
    let done = state == self::state::DONE;
    conn.execute(
        "UPDATE import_jobs SET state = ?2, updated_at = ?3, wait_until = NULL, wait_reason = NULL,
             finished_at = CASE WHEN ?4 THEN ?3 ELSE finished_at END,
             last_error = CASE WHEN ?4 THEN NULL ELSE last_error END,
             last_error_code = CASE WHEN ?4 THEN NULL ELSE last_error_code END
         WHERE account_id = ?1",
        params![account_id, state, now, done],
    )
    .map(|_| ())
    .map_err(err("import state"))
}

/// Why the import waits, and until when (`None`: it does not).
pub fn set_wait(conn: &Connection, account_id: i64, until: Option<i64>, reason: Option<&str>, now: i64) -> Result<(), String> {
    conn.execute(
        "UPDATE import_jobs SET wait_until = ?2, wait_reason = ?3, updated_at = ?4 WHERE account_id = ?1",
        params![account_id, until, reason, now],
    )
    .map(|_| ())
    .map_err(err("import wait"))
}

/// The latest problem (`None` clears it).
pub fn set_error(conn: &Connection, account_id: i64, error: Option<(&str, &str)>, now: i64) -> Result<(), String> {
    conn.execute(
        "UPDATE import_jobs SET last_error_code = ?2, last_error = ?3, updated_at = ?4 WHERE account_id = ?1",
        params![account_id, error.map(|e| e.0), error.map(|e| e.1), now],
    )
    .map(|_| ())
    .map_err(err("import error"))
}

/// What the user chose for a folders import: the source folders and whether
/// each is chosen, and where the source's own folders go here.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct FolderChoices {
    pub folders: Vec<(String, bool)>,
    pub prefix: Option<String>,
}

/// Make the account's import a folders import with these choices, or
/// Gmail's (`None`). Kept until the next start that says.
pub fn set_kind(conn: &Connection, account_id: i64, choices: Option<&FolderChoices>, now: i64) -> Result<(), String> {
    crate::db::write_atomic(conn, |conn| {
        offer(conn, account_id, now)?;
        conn.execute("DELETE FROM import_sources WHERE account_id = ?1", [account_id]).map_err(err("import folders"))?;
        conn.execute("DELETE FROM import_left_out WHERE account_id = ?1", [account_id]).map_err(err("import folders"))?;
        let (kind, prefix) = match choices {
            Some(FolderChoices { folders: list, prefix }) => {
                let mut stmt = conn
                    .prepare_cached("INSERT OR REPLACE INTO import_sources (account_id, folder, chosen) VALUES (?1, ?2, ?3)")
                    .map_err(err("import folders"))?;
                for (folder, chosen) in list {
                    stmt.execute(params![account_id, folder, chosen]).map_err(err("import folders"))?;
                }
                (Some(kind::FOLDERS), prefix.as_deref().map(str::trim).filter(|p| !p.is_empty()))
            }
            None => (None, None),
        };
        conn.execute("UPDATE import_jobs SET kind = ?2, prefix = ?3, updated_at = ?4 WHERE account_id = ?1", params![account_id, kind, prefix, now])
            .map(|_| ())
            .map_err(err("import kind"))
    })
}

/// The source folders the user chose or left out (folder → chosen).
pub fn choices(conn: &Connection, account_id: i64) -> Result<HashMap<String, bool>, String> {
    let mut stmt = conn.prepare_cached("SELECT folder, chosen FROM import_sources WHERE account_id = ?1").map_err(err("import folders"))?;
    let rows = stmt.query_map([account_id], |r| Ok((r.get::<_, String>(0)?, r.get::<_, bool>(1)?))).map_err(err("import folders"))?;
    rows.collect::<Result<_, _>>().map_err(err("import folders"))
}

/// What the folders import found at its start: the messages in the chosen
/// folders (replacing the estimate) and whether the folders here take tags.
pub fn set_total(conn: &Connection, account_id: i64, total: u32, tags_ok: bool) -> Result<(), String> {
    conn.execute("UPDATE import_jobs SET total_estimate = ?2, tags_ok = ?3 WHERE account_id = ?1", params![account_id, total, tags_ok])
        .map(|_| ())
        .map_err(err("import found"))
}

pub fn set_found(conn: &Connection, account_id: i64, total: u32, tags_ok: bool) -> Result<(), String> {
    conn.execute(
        "UPDATE import_jobs SET total_estimate = COALESCE(total_estimate, ?2), tags_ok = ?3 WHERE account_id = ?1",
        params![account_id, total, tags_ok],
    )
    .map(|_| ())
    .map_err(err("import found"))
}

// ---------------------------------------------------------------------------
// Folders left out
// ---------------------------------------------------------------------------

/// Why a source folder was left out.
pub mod left_out {
    /// The folder here could not be made or opened.
    pub const HERE: &str = "here";
    /// The other server refused to open it (its answer in `detail`).
    pub const SOURCE: &str = "source";
}

/// A source folder a folders import left out, so far.
#[derive(Debug, Clone, PartialEq, serde::Serialize)]
pub struct LeftOut {
    /// As the server lists it.
    #[serde(skip)]
    pub folder: String,
    /// Decoded, its levels joined by "/".
    pub display: String,
    /// [`left_out::HERE`] or [`left_out::SOURCE`].
    pub reason: String,
    pub detail: Option<String>,
}

pub fn set_left_out(conn: &Connection, account_id: i64, f: &LeftOut, now: i64) -> Result<(), String> {
    conn.execute(
        "INSERT INTO import_left_out (account_id, folder, display, reason, detail, at) VALUES (?1, ?2, ?3, ?4, ?5, ?6)
         ON CONFLICT (account_id, folder) DO UPDATE SET display = ?3, reason = ?4, detail = ?5, at = ?6",
        params![account_id, f.folder, f.display, f.reason, f.detail, now],
    )
    .map(|_| ())
    .map_err(err("import left out"))
}

/// A folder imported after all (or opened now).
pub fn clear_left_out(conn: &Connection, account_id: i64, folder: &str) -> Result<(), String> {
    conn.execute("DELETE FROM import_left_out WHERE account_id = ?1 AND folder = ?2", params![account_id, folder])
        .map(|_| ())
        .map_err(err("import left out"))
}

/// Keep only the rows of these folders (the ones still planned).
pub fn keep_left_out(conn: &Connection, account_id: i64, folders: &[String]) -> Result<(), String> {
    let keep: HashSet<&str> = folders.iter().map(String::as_str).collect();
    for f in left_out_list(conn, account_id)? {
        if !keep.contains(f.folder.as_str()) {
            clear_left_out(conn, account_id, &f.folder)?;
        }
    }
    Ok(())
}

/// The folders left out, by name.
pub fn left_out_list(conn: &Connection, account_id: i64) -> Result<Vec<LeftOut>, String> {
    let mut stmt = conn
        .prepare_cached("SELECT folder, display, reason, detail FROM import_left_out WHERE account_id = ?1 ORDER BY display")
        .map_err(err("import left out"))?;
    let rows = stmt
        .query_map([account_id], |r| Ok(LeftOut { folder: r.get(0)?, display: r.get(1)?, reason: r.get(2)?, detail: r.get(3)? }))
        .map_err(err("import left out"))?;
    rows.collect::<Result<_, _>>().map_err(err("import left out"))
}

// ---------------------------------------------------------------------------
// Where it stands in a source folder
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FolderPos {
    pub uid_validity: u32,
    pub top_uid: u32,
    /// The highest UID at or below `top_uid` not looked at yet (0: none left).
    pub cursor: u32,
    /// The highest UID above `top_uid` looked at (the final upward pass).
    pub asc_after: u32,
}

pub fn folder_pos(conn: &Connection, account_id: i64, folder: &str) -> Result<Option<FolderPos>, String> {
    conn.query_row(
        "SELECT uid_validity, top_uid, cursor, asc_after FROM import_folders WHERE account_id = ?1 AND folder = ?2",
        params![account_id, folder],
        |r| Ok(FolderPos { uid_validity: r.get(0)?, top_uid: r.get(1)?, cursor: r.get(2)?, asc_after: r.get(3)? }),
    )
    .optional()
    .map_err(err("import folder"))
}

pub fn set_folder_pos(conn: &Connection, account_id: i64, folder: &str, p: &FolderPos) -> Result<(), String> {
    conn.execute(
        "INSERT INTO import_folders (account_id, folder, uid_validity, top_uid, cursor, asc_after) VALUES (?1, ?2, ?3, ?4, ?5, ?6)
         ON CONFLICT(account_id, folder) DO UPDATE SET uid_validity = ?3, top_uid = ?4, cursor = ?5, asc_after = ?6",
        params![account_id, folder, p.uid_validity, p.top_uid, p.cursor, p.asc_after],
    )
    .map(|_| ())
    .map_err(err("import folder"))
}

// ---------------------------------------------------------------------------
// Bytes downloaded (rolling 24 hours)
// ---------------------------------------------------------------------------

pub fn log_bytes(conn: &Connection, account_id: i64, at: i64, bytes: u64) -> Result<(), String> {
    conn.execute("INSERT INTO import_bytes (account_id, at, bytes) VALUES (?1, ?2, ?3)", params![account_id, at, bytes as i64])
        .map(|_| ())
        .map_err(err("byte log"))
}

/// The account's downloads since `since`, oldest first: (time, bytes).
pub fn bytes_log(conn: &Connection, account_id: i64, since: i64) -> Result<Vec<(i64, u64)>, String> {
    let mut stmt = conn
        .prepare_cached("SELECT at, bytes FROM import_bytes WHERE account_id = ?1 AND at > ?2 ORDER BY at")
        .map_err(err("byte log"))?;
    let rows = stmt
        .query_map(params![account_id, since], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?.max(0) as u64)))
        .map_err(err("byte log"))?;
    rows.collect::<Result<_, _>>().map_err(err("byte log"))
}

pub fn prune_bytes(conn: &Connection, before: i64) -> Result<(), String> {
    conn.execute("DELETE FROM import_bytes WHERE at <= ?1", [before]).map(|_| ()).map_err(err("byte log"))
}

// ---------------------------------------------------------------------------
// Ledger rows of the import (fetch_ledger, see V072)
// ---------------------------------------------------------------------------

/// One message of an import as the ledger keeps it.
#[derive(Debug, Clone, PartialEq)]
pub struct ImportEntry {
    pub account_id: i64,
    pub remote_folder: String,
    pub remote_uid: u32,
    pub uid_validity: u32,
    /// `gm:<X-GM-MSGID>` (or `gmuid:<uidvalidity>:<uid>` when Gmail gave none).
    pub key: String,
    pub gm_msgid: Option<String>,
    /// The Message-ID with <>, when the message has a safe one.
    pub message_id: Option<String>,
    pub size: u32,
    pub at: i64,
    pub result: String,
    pub local_folder: Option<String>,
    pub local_uid: Option<u32>,
}

/// Results of import rows.
pub mod result {
    pub const IMPORT: &str = "import";
    pub const LOCAL: &str = "local";
    pub const PENDING: &str = "pending";
    pub const DRAFT: &str = "skipped: draft";
    pub const DELETED_HERE: &str = "skipped: deleted here";
    /// Marked `\Deleted` at the source (to be purged there): not imported,
    /// looked at again in a later run in case it was undeleted.
    pub const DELETED_AT_SOURCE: &str = "skipped: deleted at the source";
}

/// The import rows of these keys for the account: key → (result, local folder).
pub fn rows(conn: &Connection, account_id: i64, keys: &[String]) -> Result<HashMap<String, (String, Option<String>)>, String> {
    let mut stmt = conn
        .prepare_cached("SELECT result, local_folder FROM fetch_ledger WHERE account_id = ?1 AND message_key = ?2")
        .map_err(err("import ledger"))?;
    let mut out = HashMap::new();
    for k in keys {
        if let Some(row) = stmt.query_row(params![account_id, k], |r| Ok((r.get(0)?, r.get(1)?))).optional().map_err(err("import ledger"))? {
            out.insert(k.clone(), row);
        }
    }
    Ok(out)
}

/// Which of these UIDs of the source folder (at this UIDVALIDITY) the
/// account's import has settled: their headers need not be read again.
pub fn settled_uids(conn: &Connection, account_id: i64, folder: &str, uid_validity: u32, uids: &[u32]) -> Result<HashSet<u32>, String> {
    let mut stmt = conn
        .prepare_cached(
            "SELECT 1 FROM fetch_ledger WHERE account_id = ?1 AND remote_folder = ?2 AND uid_validity = ?3 AND remote_uid = ?4
                 AND result NOT IN ('pending', 'skipped: deleted at the source')
                 AND (gm_msgid IS NOT NULL OR message_key LIKE 'gmuid:%' OR message_key LIKE 'imp:%')",
        )
        .map_err(err("import ledger"))?;
    let mut out = HashSet::new();
    for &uid in uids {
        if stmt.exists(params![account_id, folder, uid_validity, uid]).map_err(err("import ledger"))? {
            out.insert(uid);
        }
    }
    Ok(out)
}

/// Claim a message before downloading it (`pending`). False when the ledger
/// already has it (another run, or the user's other fetch got there first).
pub fn begin(conn: &Connection, e: &ImportEntry) -> Result<bool, String> {
    let n = conn
        .execute(
            "INSERT OR IGNORE INTO fetch_ledger
                 (account_id, remote_folder, remote_uid, uid_validity, message_key, size, fetched_at, result, gm_msgid, message_id, local_folder)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, 'pending', ?8, ?9, ?10)",
            params![e.account_id, e.remote_folder, e.remote_uid, e.uid_validity, e.key, e.size, e.at, e.gm_msgid, e.message_id, e.local_folder],
        )
        .map_err(err("import ledger"))?;
    Ok(n > 0)
}

/// Record a message's result: a new row, or the result of its `pending` one.
pub fn record(conn: &Connection, e: &ImportEntry) -> Result<(), String> {
    conn.execute(
        "INSERT INTO fetch_ledger
             (account_id, remote_folder, remote_uid, uid_validity, message_key, size, fetched_at, result, gm_msgid, message_id, local_folder, local_uid)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)
         ON CONFLICT (account_id, message_key) DO UPDATE SET
             remote_uid = excluded.remote_uid, uid_validity = excluded.uid_validity, size = excluded.size,
             fetched_at = excluded.fetched_at, result = excluded.result, local_folder = excluded.local_folder,
             local_uid = excluded.local_uid
         WHERE fetch_ledger.result = 'pending'",
        params![
            e.account_id, e.remote_folder, e.remote_uid, e.uid_validity, e.key, e.size, e.at, e.result, e.gm_msgid, e.message_id,
            e.local_folder, e.local_uid
        ],
    )
    .map(|_| ())
    .map_err(err("import ledger"))
}

/// Drop the row of a message skipped as deleted at the source that is no
/// longer marked so (undeleted there): it is looked at anew.
pub fn forget_deleted_at_source(conn: &Connection, account_id: i64, key: &str) -> Result<(), String> {
    conn.execute(
        "DELETE FROM fetch_ledger WHERE account_id = ?1 AND message_key = ?2 AND result = ?3",
        params![account_id, key, result::DELETED_AT_SOURCE],
    )
    .map(|_| ())
    .map_err(err("import ledger"))
}

/// Drop the `pending` row of a message that certainly did not arrive.
pub fn forget_pending(conn: &Connection, account_id: i64, key: &str) -> Result<(), String> {
    conn.execute("DELETE FROM fetch_ledger WHERE account_id = ?1 AND message_key = ?2 AND result = 'pending'", params![account_id, key])
        .map(|_| ())
        .map_err(err("import ledger"))
}

// ---------------------------------------------------------------------------
// The folders import's ledger rows (keys `imp:...`, with a fingerprint)
// ---------------------------------------------------------------------------

/// `begin` for the folders import: the claim and its fingerprint at once.
pub fn begin_fp(conn: &Connection, e: &ImportEntry, fingerprint: &str) -> Result<bool, String> {
    crate::db::write_atomic(conn, |conn| {
        let new = begin(conn, e)?;
        set_fingerprint(conn, e.account_id, &e.key, fingerprint)?;
        Ok(new)
    })
}

/// `record` for the folders import, with the message's fingerprint.
pub fn record_fp(conn: &Connection, e: &ImportEntry, fingerprint: &str) -> Result<(), String> {
    crate::db::write_atomic(conn, |conn| {
        record(conn, e)?;
        set_fingerprint(conn, e.account_id, &e.key, fingerprint)
    })
}

fn set_fingerprint(conn: &Connection, account_id: i64, key: &str, fingerprint: &str) -> Result<(), String> {
    conn.execute(
        "UPDATE fetch_ledger SET fingerprint = ?3 WHERE account_id = ?1 AND message_key = ?2 AND fingerprint IS NULL",
        params![account_id, key, fingerprint],
    )
    .map(|_| ())
    .map_err(err("import ledger"))
}

/// A row of the folders import found by its fingerprint.
#[derive(Debug, Clone, PartialEq)]
pub struct FingerprintRow {
    pub key: String,
    pub result: String,
    pub local_folder: Option<String>,
    pub uid_validity: u32,
}

/// The account's rows of the source folder with these fingerprints (any
/// UIDVALIDITY): fingerprint → its row. A folder renumbered at the source
/// finds what it imported before by them.
pub fn by_fingerprint(conn: &Connection, account_id: i64, folder: &str, fingerprints: &[String]) -> Result<HashMap<String, FingerprintRow>, String> {
    let mut stmt = conn
        .prepare_cached(
            "SELECT message_key, result, local_folder, uid_validity FROM fetch_ledger
             WHERE account_id = ?1 AND remote_folder = ?2 AND fingerprint = ?3 ORDER BY id LIMIT 1",
        )
        .map_err(err("import ledger"))?;
    let mut out = HashMap::new();
    for fp in fingerprints {
        let row = stmt
            .query_row(params![account_id, folder, fp], |r| {
                Ok(FingerprintRow { key: r.get(0)?, result: r.get(1)?, local_folder: r.get(2)?, uid_validity: r.get(3)? })
            })
            .optional()
            .map_err(err("import ledger"))?;
        if let Some(row) = row {
            out.insert(fp.clone(), row);
        }
    }
    Ok(out)
}

/// Move a row of the folders import to the message's new key and UID (its
/// folder was renumbered at the source): counted once, and settled by UID
/// from then on. False when the new key has a row already.
pub fn rekey(conn: &Connection, account_id: i64, old_key: &str, new_key: &str, uid_validity: u32, uid: u32) -> Result<bool, String> {
    let n = conn
        .execute(
            "UPDATE OR IGNORE fetch_ledger SET message_key = ?3, uid_validity = ?4, remote_uid = ?5 WHERE account_id = ?1 AND message_key = ?2",
            params![account_id, old_key, new_key, uid_validity, uid],
        )
        .map_err(err("import ledger"))?;
    Ok(n > 0)
}

/// Which of these UIDs of the source folder (at this UIDVALIDITY) the
/// ongoing fetch of the account delivered here (by the INBOX fetch, its
/// backfill or the spam fetch): mail without a Message-ID is known by them.
pub fn fetched_uids(conn: &Connection, account_id: i64, folder: &str, uid_validity: u32, uids: &[u32]) -> Result<HashSet<u32>, String> {
    let mut stmt = conn
        .prepare_cached(
            "SELECT 1 FROM fetch_ledger WHERE account_id = ?1 AND remote_folder = ?2 AND uid_validity = ?3 AND remote_uid = ?4
                 AND result IN ('lmtp', 'append', 'local') AND gm_msgid IS NULL
                 AND message_key NOT LIKE 'gmuid:%' AND message_key NOT LIKE 'imp:%'",
        )
        .map_err(err("ledger lookup"))?;
    let mut out = HashSet::new();
    for &uid in uids {
        if stmt.exists(params![account_id, folder, uid_validity, uid]).map_err(err("ledger lookup"))? {
            out.insert(uid);
        }
    }
    Ok(out)
}

/// The folders here this account's folders import put a message with this
/// Message-ID in, from source folders other than `folder` (Message-ID →
/// folders here): such a copy is the import's own, not mail that was here.
pub fn imported_from_elsewhere(conn: &Connection, account_id: i64, folder: &str, message_ids: &[String]) -> Result<HashMap<String, HashSet<String>>, String> {
    let mut stmt = conn
        .prepare_cached(
            "SELECT local_folder FROM fetch_ledger WHERE account_id = ?1 AND message_id = ?2 AND remote_folder != ?3
                 AND message_key LIKE 'imp:%' AND result = 'import' AND local_folder IS NOT NULL",
        )
        .map_err(err("ledger lookup"))?;
    let mut out: HashMap<String, HashSet<String>> = HashMap::new();
    for id in message_ids {
        let rows = stmt.query_map(params![account_id, id, folder], |r| r.get::<_, String>(0)).map_err(err("ledger lookup"))?;
        for f in rows {
            out.entry(id.clone()).or_default().insert(f.map_err(err("ledger lookup"))?);
        }
    }
    Ok(out)
}

/// `fetch_accounts::ledger_known` for the folders import: whether the
/// account's ledger has this Message-ID as delivered here, leaving out the
/// import's own rows of other source folders (a message filed in two folders
/// at the source comes into both). An import row of this folder counts only
/// when it is the same message (its fingerprint, else its size): two
/// different mails with one Message-ID in a folder (scripts, some devices)
/// both come in.
pub fn known_for_folder(conn: &Connection, account_id: i64, folder: &str, message_id: &str, size: u32, fingerprint: &str) -> Result<bool, String> {
    let mut stmt = conn
        .prepare_cached(
            "SELECT message_key, size, fingerprint FROM fetch_ledger WHERE account_id = ?1 AND result != 'pending'
                 AND (message_key = ?2
                      OR (message_id = ?2 AND result IN ('import', 'local') AND NOT (message_key LIKE 'imp:%' AND remote_folder != ?3)))",
        )
        .map_err(err("ledger lookup"))?;
    let rows = stmt
        .query_map(params![account_id, message_id, folder], |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?, r.get::<_, Option<String>>(2)?)))
        .map_err(err("ledger lookup"))?;
    for row in rows {
        let (key, row_size, row_fp) = row.map_err(err("ledger lookup"))?;
        let same = if !key.starts_with("imp:") {
            // The ongoing fetch's row of this Message-ID.
            true
        } else {
            match row_fp {
                Some(fp) => fp == fingerprint,
                None => row_size == i64::from(size),
            }
        };
        if same {
            return Ok(true);
        }
    }
    Ok(false)
}

/// Which of these Message-IDs are here already by the user's fetching: a
/// delivered row of the ongoing fetch (any account), or an imported row of
/// another import (any account; `account_id`'s own rows are keyed by Gmail
/// id and checked by key).
pub fn delivered_ids(conn: &Connection, account_id: i64, message_ids: &[String]) -> Result<HashSet<String>, String> {
    let mut stmt = conn
        .prepare_cached(
            "SELECT 1 FROM fetch_ledger WHERE
                 (message_key = ?1 AND result IN ('lmtp', 'append', 'local'))
              OR (message_id = ?1 AND result = 'import' AND account_id != ?2)",
        )
        .map_err(err("ledger lookup"))?;
    let mut out = HashSet::new();
    for id in message_ids {
        if stmt.exists(params![id, account_id]).map_err(err("ledger lookup"))? {
            out.insert(id.clone());
        }
    }
    Ok(out)
}

/// Which of these Message-IDs an import has a row of (any account, any
/// result): cleanup at the source never trashes them by a copy here.
pub fn imported_ids(conn: &Connection, message_ids: &[String]) -> Result<HashSet<String>, String> {
    let mut stmt = conn
        .prepare_cached("SELECT 1 FROM fetch_ledger WHERE message_id = ?1 AND (gm_msgid IS NOT NULL OR message_key LIKE 'gmuid:%' OR message_key LIKE 'imp:%')")
        .map_err(err("ledger lookup"))?;
    let mut out = HashSet::new();
    for id in message_ids {
        if stmt.exists([id]).map_err(err("ledger lookup"))? {
            out.insert(id.clone());
        }
    }
    Ok(out)
}

/// What an import has done so far (from its ledger rows).
#[derive(Debug, Clone, Default, PartialEq, serde::Serialize)]
pub struct Counts {
    /// Every message looked at (any result but pending).
    pub processed: u32,
    pub imported: u32,
    /// Here already (fetched before, by another account, or a copy here).
    pub already_here: u32,
    /// Deleted here on purpose before: not imported again.
    pub deleted_here: u32,
    pub drafts: u32,
    /// Marked deleted at the source (folders import): not imported.
    pub deleted_at_source: u32,
    pub too_large: u32,
    pub failed: u32,
    /// Size of the imported messages.
    pub bytes: u64,
}

fn is_import_row() -> &'static str {
    "account_id = ?1 AND (gm_msgid IS NOT NULL OR message_key LIKE 'gmuid:%' OR message_key LIKE 'imp:%')"
}

pub fn counts(conn: &Connection, account_id: i64) -> Result<Counts, String> {
    let mut stmt = conn
        .prepare_cached(&format!("SELECT result, COUNT(*), COALESCE(SUM(size), 0) FROM fetch_ledger WHERE {} GROUP BY result", is_import_row()))
        .map_err(err("import counts"))?;
    let rows = stmt
        .query_map([account_id], |r| Ok((r.get::<_, String>(0)?, r.get::<_, u32>(1)?, r.get::<_, i64>(2)?)))
        .map_err(err("import counts"))?;
    let mut c = Counts::default();
    for row in rows {
        let (result, n, size) = row.map_err(err("import counts"))?;
        if result == result::PENDING {
            continue;
        }
        c.processed += n;
        match result.as_str() {
            result::IMPORT => {
                c.imported += n;
                c.bytes += size.max(0) as u64;
            }
            result::LOCAL => c.already_here += n,
            result::DRAFT => c.drafts += n,
            result::DELETED_HERE => c.deleted_here += n,
            result::DELETED_AT_SOURCE => c.deleted_at_source += n,
            r if r.starts_with("skipped: too large") => c.too_large += n,
            _ => c.failed += n,
        }
    }
    Ok(c)
}

/// The latest reasons messages failed (for the summary).
pub fn failures(conn: &Connection, account_id: i64, limit: u32) -> Result<Vec<String>, String> {
    let mut stmt = conn
        .prepare(&format!(
            "SELECT result FROM fetch_ledger WHERE {} AND result LIKE 'failed:%' ORDER BY fetched_at DESC, id DESC LIMIT ?2",
            is_import_row()
        ))
        .map_err(err("import failures"))?;
    let rows = stmt.query_map(params![account_id, limit], |r| r.get(0)).map_err(err("import failures"))?;
    rows.collect::<Result<_, _>>().map_err(err("import failures"))
}

// ---------------------------------------------------------------------------
// Quiet marks: imported mail is not new mail
// ---------------------------------------------------------------------------

/// Before the APPEND: a message with this Message-ID arriving in `folder` is imported.
pub fn quiet_by_id(conn: &Connection, folder: &str, message_id: &str, now: i64) -> Result<(), String> {
    conn.execute("INSERT INTO import_quiet (folder, message_id, created_at) VALUES (?1, ?2, ?3)", params![folder, message_id, now])
        .map(|_| ())
        .map_err(err("quiet mark"))
}

/// After the APPEND: the UID it got (APPENDUID).
pub fn quiet_by_uid(conn: &Connection, folder: &str, uid: u32, now: i64) -> Result<(), String> {
    conn.execute("INSERT INTO import_quiet (folder, uid, created_at) VALUES (?1, ?2, ?3)", params![folder, uid, now])
        .map(|_| ())
        .map_err(err("quiet mark"))
}

/// Whether the message `uid` (with this Message-ID) of `folder` was imported.
pub fn is_quiet(conn: &Connection, folder: &str, uid: u32, message_id: Option<&str>) -> bool {
    conn.prepare_cached(
        "SELECT 1 FROM import_quiet WHERE folder = ?1 AND (uid = ?2 OR (?3 IS NOT NULL AND message_id = ?3)) LIMIT 1",
    )
    .and_then(|mut s| s.exists(params![folder, uid, message_id]))
    .unwrap_or(false)
}

pub fn prune_quiet(conn: &Connection, before: i64) -> Result<(), String> {
    conn.execute("DELETE FROM import_quiet WHERE created_at < ?1", [before]).map(|_| ()).map_err(err("quiet marks"))
}

/// Messages here waiting for the deep indexer (bodies not read yet).
pub fn index_backlog(conn: &Connection) -> u32 {
    conn.query_row("SELECT COUNT(*) FROM messages WHERE indexed = 0 AND index_failures < 3", [], |r| r.get(0)).unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::pool::open_test_db;

    fn account(conn: &Connection) -> i64 {
        conn.execute(
            "INSERT INTO fetch_accounts (name, host, username, password_enc, created_at, updated_at) VALUES ('g', 'imap.gmail.com', 'anna@gmail.example', x'00', 1, 1)",
            [],
        )
        .unwrap();
        conn.last_insert_rowid()
    }

    fn entry(account_id: i64, gm: &str, mid: Option<&str>, result: &str) -> ImportEntry {
        ImportEntry {
            account_id,
            remote_folder: "[Gmail]/All Mail".into(),
            remote_uid: 1,
            uid_validity: 1,
            key: format!("gm:{gm}"),
            gm_msgid: Some(gm.into()),
            message_id: mid.map(str::to_string),
            size: 100,
            at: 10,
            result: result.into(),
            local_folder: Some("Archive".into()),
            local_uid: None,
        }
    }

    #[test]
    fn jobs_start_stop_and_restart() {
        let conn = open_test_db();
        let a = account(&conn);
        assert!(get_job(&conn, a).unwrap().is_none());
        offer(&conn, a, 5).unwrap();
        assert_eq!(get_job(&conn, a).unwrap().unwrap().state, state::OFFERED);
        set_estimate(&conn, a, 1000, 5 << 20, 6).unwrap();
        start(&conn, a, 7).unwrap();
        let j = get_job(&conn, a).unwrap().unwrap();
        assert_eq!((j.state.as_str(), j.started_at, j.total_estimate), (state::RUNNING, Some(7), Some(1000)));
        assert_eq!(running(&conn).unwrap(), Some(a));
        set_folder_pos(&conn, a, "[Gmail]/All Mail", &FolderPos { uid_validity: 1, top_uid: 9, cursor: 4, asc_after: 9 }).unwrap();
        set_state(&conn, a, state::STOPPED, 8).unwrap();
        start(&conn, a, 9).unwrap();
        assert_eq!(get_job(&conn, a).unwrap().unwrap().started_at, Some(7), "resumed");
        assert!(folder_pos(&conn, a, "[Gmail]/All Mail").unwrap().is_some());
        set_state(&conn, a, state::DONE, 10).unwrap();
        assert_eq!(get_job(&conn, a).unwrap().unwrap().finished_at, Some(10));
        start(&conn, a, 11).unwrap();
        assert!(folder_pos(&conn, a, "[Gmail]/All Mail").unwrap().is_none(), "run again from the top");
        assert_eq!(get_job(&conn, a).unwrap().unwrap().finished_at, None);
    }

    #[test]
    fn ledger_rows_counts_and_lookups() {
        let conn = open_test_db();
        let a = account(&conn);
        let b = account(&conn);
        assert!(begin(&conn, &entry(a, "1", Some("<one@x>"), "pending")).unwrap());
        assert!(!begin(&conn, &entry(a, "1", Some("<one@x>"), "pending")).unwrap(), "claimed once");
        record(&conn, &ImportEntry { local_uid: Some(5), ..entry(a, "1", Some("<one@x>"), result::IMPORT) }).unwrap();
        record(&conn, &entry(a, "2", None, result::DRAFT)).unwrap();
        record(&conn, &entry(a, "3", Some("<three@x>"), result::LOCAL)).unwrap();
        record(&conn, &entry(a, "4", Some("<four@x>"), "failed: refused here")).unwrap();
        record(&conn, &entry(a, "5", Some("<five@x>"), "skipped: too large (60.0 MB)")).unwrap();
        // A settled row is not overwritten.
        record(&conn, &entry(a, "1", Some("<one@x>"), "failed: x")).unwrap();
        let c = counts(&conn, a).unwrap();
        assert_eq!(c, Counts { processed: 5, imported: 1, already_here: 1, deleted_here: 0, drafts: 1, deleted_at_source: 0, too_large: 1, failed: 1, bytes: 100 });
        assert_eq!(failures(&conn, a, 5).unwrap(), vec!["failed: refused here".to_string()]);
        assert_eq!(rows(&conn, a, &["gm:1".into()]).unwrap()["gm:1"].0, result::IMPORT);

        // Imported by account a: here already for account b's import, not a's.
        let ids = vec!["<one@x>".to_string(), "<three@x>".to_string()];
        assert_eq!(delivered_ids(&conn, b, &ids).unwrap(), HashSet::from(["<one@x>".to_string()]));
        assert!(delivered_ids(&conn, a, &ids).unwrap().is_empty());
        // The ongoing fetch's row counts for every account.
        conn.execute(
            "INSERT INTO fetch_ledger (account_id, remote_folder, remote_uid, uid_validity, message_key, size, fetched_at, result) VALUES (?1, 'INBOX', 1, 1, '<three@x>', 1, 1, 'append')",
            [b],
        )
        .unwrap();
        assert_eq!(delivered_ids(&conn, a, &ids).unwrap(), HashSet::from(["<three@x>".to_string()]));
        // Every import row's Message-ID is kept from cleanup.
        assert_eq!(imported_ids(&conn, &ids).unwrap().len(), 2);
        assert!(imported_ids(&conn, &["<other@x>".to_string()]).unwrap().is_empty());
        // Import rows are not "not delivered" for the account card.
        assert_eq!(crate::db::fetch_accounts::not_delivered(&conn, a).0, 0);
    }

    #[test]
    fn bytes_and_quiet_marks() {
        let conn = open_test_db();
        let a = account(&conn);
        log_bytes(&conn, a, 100, 10).unwrap();
        log_bytes(&conn, a, 200, 20).unwrap();
        assert_eq!(bytes_log(&conn, a, 100).unwrap(), vec![(200, 20)]);
        prune_bytes(&conn, 150).unwrap();
        assert_eq!(bytes_log(&conn, a, 0).unwrap(), vec![(200, 20)]);

        quiet_by_id(&conn, "INBOX", "<a@x>", 100).unwrap();
        quiet_by_uid(&conn, "Archive", 7, 100).unwrap();
        assert!(is_quiet(&conn, "INBOX", 99, Some("<a@x>")));
        assert!(!is_quiet(&conn, "INBOX", 99, Some("<b@x>")));
        assert!(!is_quiet(&conn, "INBOX", 99, None));
        assert!(is_quiet(&conn, "Archive", 7, None));
        assert!(!is_quiet(&conn, "INBOX", 7, None));
        prune_quiet(&conn, 101).unwrap();
        assert!(!is_quiet(&conn, "Archive", 7, None));
    }
}
