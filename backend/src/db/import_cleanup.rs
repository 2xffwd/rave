//! Remove imported mail at the source (`crate::fetch::source_cleanup`, V121):
//! which of an account's imported messages can go at the source (by folder
//! here), the batch the user confirmed, and how each message of it went.

use std::collections::{BTreeMap, HashMap, HashSet};

use rusqlite::{params, Connection, OptionalExtension};
use serde::Serialize;

use crate::db::fetch_accounts::{local_copies, LocalCopy};
use crate::fetch::matching::sizes_match;

fn err(what: &str) -> impl Fn(rusqlite::Error) -> String + '_ {
    move |e| format!("{what}: {e}")
}

/// Batch states.
pub mod state {
    pub const RUNNING: &str = "running";
    pub const DONE: &str = "done";
    /// Stopped by the user: what was not moved yet stays at the source.
    pub const STOPPED: &str = "stopped";
    /// Cannot go on (no trash folder at the source, the login refused).
    pub const ERROR: &str = "error";
}

/// How a message of a batch went (`fetch_ledger.mirror_result`).
pub mod outcome {
    /// Moved to the source's trash. Final.
    pub const MOVED: &str = "moved";
    /// No longer at the source (also: moved by a run whose answer was lost). Final.
    pub const GONE: &str = "gone";
    /// At the source, but not the message imported (UIDVALIDITY, Gmail's id,
    /// Message-ID or size changed). Stays there.
    pub const CHANGED: &str = "skipped: changed";
    /// The copy here is gone (or only in the Trash here). Stays there.
    pub const NOT_HERE: &str = "skipped: not here";
    /// Another imported message has its Message-ID. Stays there.
    pub const AMBIGUOUS: &str = "skipped: ambiguous";
}

/// Import rows of an account (keyed on Gmail's id, see V072).
const IMPORT_ROW: &str = "l.account_id = ?1 AND (l.gm_msgid IS NOT NULL OR l.message_key LIKE 'gmuid:%' OR l.message_key LIKE 'imp:%')";

/// Why an imported message cannot go at the source now.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Skip {
    /// Not imported: failed, too large, a draft, deleted here before, or begun only.
    NotImported,
    /// Without a Message-ID its copy here cannot be checked.
    NoId,
    /// Another imported message of the account has the same Message-ID.
    Ambiguous,
    /// No copy here (outside the Trash) of about its size: moved, deleted, or
    /// in a folder Rave has not fully loaded yet.
    NotHere,
}

/// One imported message: where its copy is here, and whether its original can go.
#[derive(Debug, Clone, PartialEq)]
pub struct Classified {
    pub ledger_id: i64,
    /// The folder here: where the copy is now when verified, else where the import put it.
    pub folder: String,
    pub skip: Option<Skip>,
}

/// Every not yet removed imported message of the account, classified from
/// Rave's records and its cache of the mailbox here (nothing at the source
/// is looked at; the batch checks each message there before moving it).
pub fn classify(conn: &Connection, account_id: i64) -> Result<Vec<Classified>, String> {
    let mut stmt = conn
        .prepare(&format!(
            "SELECT l.id, l.result, l.message_id, l.size, COALESCE(l.local_folder, '') FROM fetch_ledger l
             WHERE {IMPORT_ROW} AND (l.mirror_result IS NULL OR l.mirror_result NOT IN ('{}', '{}', '{}'))
             ORDER BY l.id",
            outcome::MOVED,
            outcome::GONE,
            crate::db::fetch_accounts::settled::STALE
        ))
        .map_err(err("imported messages"))?;
    let rows: Vec<(i64, String, Option<String>, u32, String)> = stmt
        .query_map([account_id], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)))
        .map_err(err("imported messages"))?
        .collect::<Result<_, _>>()
        .map_err(err("imported messages"))?;
    // Message-IDs more than one imported message of the account has (whatever their result).
    let mut seen: HashMap<&str, u32> = HashMap::new();
    let mut all = conn
        .prepare(&format!("SELECT l.message_id FROM fetch_ledger l WHERE {IMPORT_ROW} AND l.message_id IS NOT NULL"))
        .map_err(err("imported messages"))?;
    let ids: Vec<String> = all
        .query_map([account_id], |r| r.get(0))
        .map_err(err("imported messages"))?
        .collect::<Result<_, _>>()
        .map_err(err("imported messages"))?;
    for id in &ids {
        *seen.entry(id.as_str()).or_default() += 1;
    }
    let wanted: Vec<String> = rows
        .iter()
        .filter(|r| is_imported(&r.1))
        .filter_map(|r| r.2.clone())
        .filter(|id| seen.get(id.as_str()).copied().unwrap_or(0) == 1)
        .collect();
    let copies = copies_outside_trash(conn, &wanted)?;
    Ok(rows
        .into_iter()
        .map(|(ledger_id, result, message_id, size, local_folder)| {
            let (folder, skip) = if !is_imported(&result) {
                (local_folder, Some(Skip::NotImported))
            } else if let Some(id) = message_id {
                if seen.get(id.as_str()).copied().unwrap_or(0) > 1 {
                    (local_folder, Some(Skip::Ambiguous))
                } else {
                    match verified_copy(copies.get(&id), &local_folder, size) {
                        Some(f) => (f, None),
                        None => (local_folder, Some(Skip::NotHere)),
                    }
                }
            } else {
                (local_folder, Some(Skip::NoId))
            };
            Classified { ledger_id, folder, skip }
        })
        .collect())
}

/// Imported here by the import, or found here already by it.
fn is_imported(result: &str) -> bool {
    result == crate::db::fetch_import::result::IMPORT || result == crate::db::fetch_import::result::LOCAL
}

/// The copies here of these Message-IDs, leaving out those in the Trash
/// (about to go here too).
pub fn copies_outside_trash(conn: &Connection, message_ids: &[String]) -> Result<HashMap<String, Vec<LocalCopy>>, String> {
    let trash: HashSet<String> = crate::db::folders::get_all_folders(conn)?
        .into_iter()
        .filter(|f| crate::folder_kind::is_trash(&f.name, &f.flags))
        .map(|f| f.name)
        .collect();
    let mut found = local_copies(conn, message_ids)?;
    for copies in found.values_mut() {
        copies.retain(|c| !trash.contains(&c.folder));
    }
    found.retain(|_, c| !c.is_empty());
    Ok(found)
}

/// The folder of a copy of about this size (the import adds a few headers),
/// preferring the one the import put it in.
fn verified_copy(copies: Option<&Vec<LocalCopy>>, local_folder: &str, size: u32) -> Option<String> {
    let close: Vec<&LocalCopy> = copies?.iter().filter(|c| size == 0 || sizes_match(c.size, size)).collect();
    close.iter().find(|c| c.folder == local_folder).or(close.first()).map(|c| c.folder.clone())
}

/// One folder here in a preview.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct FolderCounts {
    pub folder: String,
    /// Imported, the copy here checked: can go at the source.
    pub verified: u32,
    /// Stay at the source (see the totals for why).
    pub skipped: u32,
}

/// What the account's imported mail looks like for removal at the source.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct Preview {
    pub folders: Vec<FolderCounts>,
    pub verified: u32,
    pub not_imported: u32,
    pub no_id: u32,
    pub ambiguous: u32,
    pub not_here: u32,
    /// Already removed at the source by an earlier batch (moved or gone).
    pub removed: u32,
    /// Stands for the verified messages listed (every folder): confirming
    /// sends it back, and a batch starts only while it still matches.
    pub token: String,
}

/// A short hash of the verified messages' ledger ids.
fn token_of(verified: &[i64]) -> String {
    use sha2::{Digest, Sha256};
    let mut ids = verified.to_vec();
    ids.sort_unstable();
    let text = ids.iter().map(i64::to_string).collect::<Vec<_>>().join(",");
    Sha256::digest(text.as_bytes()).iter().take(16).map(|b| format!("{b:02x}")).collect()
}

pub fn preview(conn: &Connection, account_id: i64) -> Result<Preview, String> {
    let mut by_folder: BTreeMap<String, FolderCounts> = BTreeMap::new();
    let mut p = Preview::default();
    let classified = classify(conn, account_id)?;
    p.token = token_of(&verified_ids(&classified));
    for c in classified {
        // Never placed here (a draft, a message not downloaded): counted, not listed.
        if c.folder.is_empty() {
            match c.skip {
                Some(Skip::NoId) => p.no_id += 1,
                Some(Skip::Ambiguous) => p.ambiguous += 1,
                Some(Skip::NotHere) => p.not_here += 1,
                _ => p.not_imported += 1,
            }
            continue;
        }
        let f = by_folder.entry(c.folder.clone()).or_insert_with(|| FolderCounts { folder: c.folder.clone(), ..Default::default() });
        match c.skip {
            None => {
                f.verified += 1;
                p.verified += 1;
            }
            Some(s) => {
                f.skipped += 1;
                match s {
                    Skip::NotImported => p.not_imported += 1,
                    Skip::NoId => p.no_id += 1,
                    Skip::Ambiguous => p.ambiguous += 1,
                    Skip::NotHere => p.not_here += 1,
                }
            }
        }
    }
    p.removed = conn
        .query_row(
            &format!("SELECT COUNT(*) FROM fetch_ledger l WHERE {IMPORT_ROW} AND l.mirror_result IN ('{}', '{}')", outcome::MOVED, outcome::GONE),
            [account_id],
            |r| r.get(0),
        )
        .map_err(err("imported messages"))?;
    p.folders = by_folder.into_values().collect();
    Ok(p)
}

// ---------------------------------------------------------------------------
// The batch
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct Batch {
    pub state: String,
    pub folders: Vec<String>,
    pub total: u32,
    pub moved: u32,
    pub gone: u32,
    pub skipped: u32,
    /// Where they go at the source (known once the batch has connected).
    pub trash: Option<String>,
    pub created_at: i64,
    pub updated_at: i64,
    pub finished_at: Option<i64>,
    pub wait_until: Option<i64>,
    pub last_error: Option<String>,
    /// Confirmed and not handled yet.
    pub remaining: u32,
}

pub fn get(conn: &Connection, account_id: i64) -> Result<Option<Batch>, String> {
    let b = conn
        .query_row(
            "SELECT state, folders, total, moved, gone, skipped, trash, created_at, updated_at, finished_at, wait_until, last_error
             FROM import_cleanups WHERE account_id = ?1",
            [account_id],
            |r| {
                let folders: String = r.get(1)?;
                Ok(Batch {
                    state: r.get(0)?,
                    folders: serde_json::from_str(&folders).unwrap_or_default(),
                    total: r.get(2)?,
                    moved: r.get(3)?,
                    gone: r.get(4)?,
                    skipped: r.get(5)?,
                    trash: r.get(6)?,
                    created_at: r.get(7)?,
                    updated_at: r.get(8)?,
                    finished_at: r.get(9)?,
                    wait_until: r.get(10)?,
                    last_error: r.get(11)?,
                    remaining: 0,
                })
            },
        )
        .optional()
        .map_err(err("source cleanup"))?;
    let Some(mut b) = b else { return Ok(None) };
    b.remaining = remaining(conn, account_id)?;
    Ok(Some(b))
}

/// The accounts whose batch is running.
pub fn running(conn: &Connection) -> Result<Vec<i64>, String> {
    let mut stmt = conn.prepare("SELECT account_id FROM import_cleanups WHERE state = 'running'").map_err(err("source cleanup"))?;
    let rows = stmt.query_map([], |r| r.get(0)).map_err(err("source cleanup"))?;
    rows.collect::<Result<_, _>>().map_err(err("source cleanup"))
}

pub fn remaining(conn: &Connection, account_id: i64) -> Result<u32, String> {
    conn.query_row("SELECT COUNT(*) FROM fetch_ledger WHERE account_id = ?1 AND cleanup_queued IS NOT NULL", [account_id], |r| r.get(0))
        .map_err(err("source cleanup"))
}

fn verified_ids(classified: &[Classified]) -> Vec<i64> {
    classified.iter().filter(|c| c.skip.is_none()).map(|c| c.ledger_id).collect()
}

/// Why a batch was not started.
#[derive(Debug, Clone, PartialEq)]
pub enum Refused {
    /// A batch of the account is running.
    Busy,
    /// No folder chosen, or nothing verified in them.
    Nothing,
    /// The verified messages are not those previewed (the token differs):
    /// something changed since; preview again. `now`: verified in the
    /// folders chosen now.
    Changed { now: u32 },
}

/// Confirm a batch: the verified messages in `folders` (here) are queued and
/// the batch runs. `token` is the preview's the user confirmed: the very
/// messages it showed as verified, not only as many.
pub fn start(conn: &Connection, account_id: i64, folders: &[String], token: &str, now: i64) -> Result<Result<u32, Refused>, String> {
    let tx = crate::db::write_tx(conn).map_err(err("source cleanup"))?;
    if get(&tx, account_id)?.is_some_and(|b| b.state == state::RUNNING) {
        return Ok(Err(Refused::Busy));
    }
    let chosen: HashSet<&str> = folders.iter().map(String::as_str).collect();
    let classified = classify(&tx, account_id)?;
    let ids: Vec<i64> = classified
        .iter()
        .filter(|c| c.skip.is_none() && chosen.contains(c.folder.as_str()))
        .map(|c| c.ledger_id)
        .collect();
    if ids.is_empty() {
        return Ok(Err(Refused::Nothing));
    }
    if token_of(&verified_ids(&classified)) != token {
        return Ok(Err(Refused::Changed { now: ids.len() as u32 }));
    }
    tx.execute("UPDATE fetch_ledger SET cleanup_queued = NULL WHERE account_id = ?1 AND cleanup_queued IS NOT NULL", [account_id])
        .map_err(err("source cleanup"))?;
    {
        let mut q = tx.prepare_cached("UPDATE fetch_ledger SET cleanup_queued = 1 WHERE id = ?1").map_err(err("source cleanup"))?;
        for id in &ids {
            q.execute([id]).map_err(err("source cleanup"))?;
        }
    }
    let list = serde_json::to_string(folders).unwrap_or_else(|_| "[]".into());
    tx.execute(
        "INSERT INTO import_cleanups (account_id, state, folders, total, created_at, updated_at) VALUES (?1, 'running', ?2, ?3, ?4, ?4)
         ON CONFLICT(account_id) DO UPDATE SET state = 'running', folders = ?2, total = ?3, moved = 0, gone = 0, skipped = 0,
             trash = NULL, created_at = ?4, updated_at = ?4, finished_at = NULL, wait_until = NULL, last_error = NULL",
        params![account_id, list, ids.len() as u32, now],
    )
    .map_err(err("source cleanup"))?;
    tx.commit().map_err(err("source cleanup"))?;
    Ok(Ok(ids.len() as u32))
}

/// End the batch (`done`, `stopped`, `error`): what is still queued stays at the source.
pub fn finish(conn: &Connection, account_id: i64, state: &str, error: Option<&str>, now: i64) -> Result<(), String> {
    conn.execute("UPDATE fetch_ledger SET cleanup_queued = NULL WHERE account_id = ?1 AND cleanup_queued IS NOT NULL", [account_id])
        .map_err(err("source cleanup"))?;
    conn.execute(
        "UPDATE import_cleanups SET state = ?2, last_error = ?3, finished_at = ?4, updated_at = ?4, wait_until = NULL WHERE account_id = ?1",
        params![account_id, state, error, now],
    )
    .map(|_| ())
    .map_err(err("source cleanup"))
}

/// The batch ran through: done, unless it was ended meanwhile (stopped).
pub fn complete(conn: &Connection, account_id: i64, now: i64) -> Result<(), String> {
    conn.execute(
        "UPDATE import_cleanups SET state = ?3, last_error = NULL, finished_at = ?2, updated_at = ?2, wait_until = NULL
         WHERE account_id = ?1 AND state = ?4",
        params![account_id, now, state::DONE, state::RUNNING],
    )
    .map(|_| ())
    .map_err(err("source cleanup"))
}

pub fn set_wait(conn: &Connection, account_id: i64, until: Option<i64>, error: Option<&str>, now: i64) -> Result<(), String> {
    conn.execute(
        "UPDATE import_cleanups SET wait_until = ?2, last_error = ?3, updated_at = ?4 WHERE account_id = ?1",
        params![account_id, until, error, now],
    )
    .map(|_| ())
    .map_err(err("source cleanup"))
}

pub fn set_trash(conn: &Connection, account_id: i64, trash: &str) -> Result<(), String> {
    conn.execute("UPDATE import_cleanups SET trash = ?2 WHERE account_id = ?1", params![account_id, trash])
        .map(|_| ())
        .map_err(err("source cleanup"))
}

/// A queued message, as the batch checks it at the source.
#[derive(Debug, Clone, PartialEq)]
pub struct Queued {
    pub ledger_id: i64,
    pub remote_folder: String,
    pub remote_uid: u32,
    pub uid_validity: u32,
    pub gm_msgid: Option<String>,
    pub message_id: Option<String>,
    pub size: u32,
    /// `import` (appended by the import) or `local` (found here by it).
    pub result: String,
}

/// The next queued messages of the account, by source folder and UID.
pub fn next(conn: &Connection, account_id: i64, limit: usize) -> Result<Vec<Queued>, String> {
    let mut stmt = conn
        .prepare_cached(
            "SELECT id, remote_folder, remote_uid, uid_validity, gm_msgid, message_id, size, result FROM fetch_ledger
             WHERE account_id = ?1 AND cleanup_queued IS NOT NULL ORDER BY remote_folder, remote_uid LIMIT ?2",
        )
        .map_err(err("source cleanup"))?;
    let rows = stmt
        .query_map(params![account_id, limit as i64], |r| {
            Ok(Queued {
                ledger_id: r.get(0)?,
                remote_folder: r.get(1)?,
                remote_uid: r.get(2)?,
                uid_validity: r.get(3)?,
                gm_msgid: r.get(4)?,
                message_id: r.get(5)?,
                size: r.get(6)?,
                result: r.get(7)?,
            })
        })
        .map_err(err("source cleanup"))?;
    rows.collect::<Result<_, _>>().map_err(err("source cleanup"))
}

/// Whether another imported message of the account has this Message-ID.
pub fn id_shared(conn: &Connection, account_id: i64, ledger_id: i64, message_id: &str) -> Result<bool, String> {
    conn.prepare_cached(&format!("SELECT 1 FROM fetch_ledger l WHERE {IMPORT_ROW} AND l.message_id = ?2 AND l.id != ?3"))
        .and_then(|mut s| s.exists(params![account_id, message_id, ledger_id]))
        .map_err(err("source cleanup"))
}

/// Record how these messages of the batch went, in one go. A message moved
/// or gone at the source is recorded even when it is no longer queued (the
/// batch was stopped while its chunk was being moved); a skip only while it
/// is queued.
pub fn record(conn: &Connection, account_id: i64, results: &[(i64, &str)], now: i64) -> Result<(), String> {
    let tx = crate::db::write_tx(conn).map_err(err("source cleanup"))?;
    let (mut moved, mut gone, mut skipped) = (0u32, 0u32, 0u32);
    {
        let mut q = tx
            .prepare_cached(
                "UPDATE fetch_ledger SET cleanup_queued = NULL, mirrored_at = ?2, mirror_result = ?3
                 WHERE id = ?1 AND account_id = ?4
                   AND (cleanup_queued IS NOT NULL
                        OR (?3 IN ('moved', 'gone') AND (mirror_result IS NULL OR mirror_result NOT IN ('moved', 'gone'))))",
            )
            .map_err(err("source cleanup"))?;
        for (id, result) in results {
            if q.execute(params![id, now, result, account_id]).map_err(err("source cleanup"))? == 0 {
                continue;
            }
            match *result {
                outcome::MOVED => moved += 1,
                outcome::GONE => gone += 1,
                _ => skipped += 1,
            }
        }
    }
    tx.execute(
        "UPDATE import_cleanups SET moved = moved + ?2, gone = gone + ?3, skipped = skipped + ?4, updated_at = ?5, wait_until = NULL, last_error = NULL
         WHERE account_id = ?1",
        params![account_id, moved, gone, skipped, now],
    )
    .map_err(err("source cleanup"))?;
    tx.commit().map_err(err("source cleanup"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::fetch_import::{record as import_record, ImportEntry};
    use crate::db::pool::open_test_db;

    fn account(conn: &Connection) -> i64 {
        conn.execute(
            "INSERT INTO fetch_accounts (name, host, username, password_enc, created_at, updated_at) VALUES ('g', 'imap.gmail.com', 'anna@gmail.example', x'00', 1, 1)",
            [],
        )
        .unwrap();
        conn.last_insert_rowid()
    }

    fn row(conn: &Connection, a: i64, gm: u32, mid: Option<&str>, result: &str, folder: &str) {
        import_record(
            conn,
            &ImportEntry {
                account_id: a,
                remote_folder: "[Gmail]/All Mail".into(),
                remote_uid: gm,
                uid_validity: 1,
                key: format!("gm:{gm}"),
                gm_msgid: Some(gm.to_string()),
                message_id: mid.map(str::to_string),
                size: 1000,
                at: 1,
                result: result.into(),
                local_folder: Some(folder.into()),
                local_uid: Some(gm),
            },
        )
        .unwrap();
    }

    fn copy(conn: &Connection, folder: &str, uid: u32, mid: &str, size: u32) {
        let flags = if folder == "Trash" { "\\Trash" } else { "" };
        crate::db::folders::insert_folder_if_new(conn, folder, Some("/"), flags).unwrap();
        crate::db::messages::upsert_message(
            conn,
            folder,
            uid,
            crate::db::messages::UpsertMessageParams { message_id: Some(mid), in_reply_to: None, references_header: None, subject: "s", from_address: "a@example.com", from_name: "", to_json: "[]", cc_json: "[]", date: "", date_epoch: 1, flags_csv: "", size, has_attachments: false, snippet: "", reaction: None },
        )
        .unwrap();
    }

    #[test]
    fn classifies_by_folder_here_and_queues_only_what_was_previewed() {
        let conn = open_test_db();
        let a = account(&conn);
        row(&conn, a, 1, Some("<in@example.com>"), "import", "INBOX");
        copy(&conn, "INBOX", 1, "<in@example.com>", 1100);
        // Filed elsewhere here since: counted where it is now.
        row(&conn, a, 2, Some("<moved@example.com>"), "import", "Archive");
        copy(&conn, "Projects", 2, "<moved@example.com>", 1100);
        row(&conn, a, 3, Some("<arch@example.com>"), "local", "Archive");
        copy(&conn, "Archive", 3, "<arch@example.com>", 1000);
        // Skipped: failed, no id, two with one id, copy gone / only in the Trash / another size.
        row(&conn, a, 4, Some("<failed@example.com>"), "failed: refused here", "Archive");
        row(&conn, a, 5, None, "import", "Archive");
        row(&conn, a, 6, Some("<twice@example.com>"), "import", "Archive");
        row(&conn, a, 7, Some("<twice@example.com>"), "import", "Archive");
        copy(&conn, "Archive", 6, "<twice@example.com>", 1000);
        row(&conn, a, 8, Some("<gone@example.com>"), "import", "Archive");
        row(&conn, a, 9, Some("<trash@example.com>"), "import", "Archive");
        copy(&conn, "Trash", 9, "<trash@example.com>", 1000);
        row(&conn, a, 10, Some("<big@example.com>"), "import", "Archive");
        copy(&conn, "Archive", 10, "<big@example.com>", 90_000);

        let p = preview(&conn, a).unwrap();
        assert_eq!((p.verified, p.not_imported, p.no_id, p.ambiguous, p.not_here, p.removed), (3, 1, 1, 2, 3, 0), "{p:?}");
        let f = |name: &str| p.folders.iter().find(|f| f.folder == name).cloned().unwrap_or_default();
        assert_eq!((f("INBOX").verified, f("Projects").verified, f("Archive").verified, f("Archive").skipped), (1, 1, 1, 7));

        let tok = p.token.clone();
        assert_eq!(start(&conn, a, &[], &tok, 5).unwrap(), Err(Refused::Nothing));
        assert_eq!(start(&conn, a, &["Archive".into()], "another preview", 5).unwrap(), Err(Refused::Changed { now: 1 }));
        assert_eq!(start(&conn, a, &["Archive".into(), "INBOX".into()], &tok, 5).unwrap(), Ok(2));
        assert_eq!(start(&conn, a, &["Projects".into()], &tok, 6).unwrap(), Err(Refused::Busy));
        let q: Vec<u32> = next(&conn, a, 10).unwrap().iter().map(|q| q.remote_uid).collect();
        assert_eq!(q, vec![1, 3]);
        let b = get(&conn, a).unwrap().unwrap();
        assert_eq!((b.state.as_str(), b.total, b.remaining), (state::RUNNING, 2, 2));

        let ids: Vec<i64> = next(&conn, a, 10).unwrap().iter().map(|q| q.ledger_id).collect();
        record(&conn, a, &[(ids[0], outcome::MOVED)], 7).unwrap();
        // A message recorded twice (a retry) is counted once.
        record(&conn, a, &[(ids[0], outcome::MOVED), (ids[1], outcome::NOT_HERE)], 8).unwrap();
        let b = get(&conn, a).unwrap().unwrap();
        assert_eq!((b.moved, b.gone, b.skipped, b.remaining), (1, 0, 1, 0));
        finish(&conn, a, state::DONE, None, 9).unwrap();
        let p = preview(&conn, a).unwrap();
        assert_eq!((p.removed, p.verified), (1, 2), "the skipped one can be chosen again");
        assert_eq!(get(&conn, a).unwrap().unwrap().finished_at, Some(9));
    }

    #[test]
    fn a_batch_started_while_another_connection_writes() {
        // start reads the ledger, then queues: on its own connection while
        // another writes, it waits instead of "database is locked".
        let p = crate::db::write_tx_tests::pair();
        let a = account(&p.a);
        row(&p.a, a, 1, Some("<a@example.com>"), "import", "INBOX");
        copy(&p.a, "INBOX", 1, "<a@example.com>", 1000);
        let tok = preview(&p.a, a).unwrap().token;
        let (r, b) = crate::db::write_tx_tests::while_writing(&p.a, p.b, move |b| start(b, a, &["INBOX".into()], &tok, 1));
        assert_eq!(r.unwrap(), Ok(1));
        assert_eq!(get(&b, a).unwrap().unwrap().state, state::RUNNING);
    }

    #[test]
    fn stopping_leaves_the_rest_unqueued() {
        let conn = open_test_db();
        let a = account(&conn);
        row(&conn, a, 1, Some("<a@example.com>"), "import", "INBOX");
        copy(&conn, "INBOX", 1, "<a@example.com>", 1000);
        let tok = preview(&conn, a).unwrap().token;
        assert_eq!(start(&conn, a, &["INBOX".into()], &tok, 1).unwrap(), Ok(1));
        finish(&conn, a, state::STOPPED, None, 2).unwrap();
        assert!(next(&conn, a, 10).unwrap().is_empty());
        assert_eq!(running(&conn).unwrap(), Vec::<i64>::new());
        assert_eq!(preview(&conn, a).unwrap().verified, 1);
        // A run that ends now completes nothing: the batch stays stopped.
        complete(&conn, a, 3).unwrap();
        assert_eq!(get(&conn, a).unwrap().unwrap().state, state::STOPPED);
    }

    /// The token stands for the very messages previewed: one verified
    /// message swapped for another (the same number) refuses the start.
    #[test]
    fn the_token_is_the_messages_not_their_number() {
        let conn = open_test_db();
        let a = account(&conn);
        row(&conn, a, 1, Some("<a@example.com>"), "import", "INBOX");
        copy(&conn, "INBOX", 1, "<a@example.com>", 1000);
        row(&conn, a, 2, Some("<b@example.com>"), "import", "INBOX");
        let p = preview(&conn, a).unwrap();
        assert_eq!(p.verified, 1);
        conn.execute("DELETE FROM messages WHERE message_id = '<a@example.com>'", []).unwrap();
        copy(&conn, "INBOX", 2, "<b@example.com>", 1000);
        assert_eq!(preview(&conn, a).unwrap().verified, 1);
        assert_eq!(start(&conn, a, &["INBOX".into()], &p.token, 2).unwrap(), Err(Refused::Changed { now: 1 }));
        let again = preview(&conn, a).unwrap().token;
        assert_ne!(again, p.token);
        assert_eq!(start(&conn, a, &["INBOX".into()], &again, 2).unwrap(), Ok(1));
    }

    /// Stopped while a chunk was being moved: what was moved is still
    /// recorded (and counted), what was skipped is not.
    #[test]
    fn moved_after_a_stop_is_still_recorded() {
        let conn = open_test_db();
        let a = account(&conn);
        for (gm, mid) in [(1, "<a@example.com>"), (2, "<b@example.com>")] {
            row(&conn, a, gm, Some(mid), "import", "INBOX");
            copy(&conn, "INBOX", gm, mid, 1000);
        }
        let tok = preview(&conn, a).unwrap().token;
        assert_eq!(start(&conn, a, &["INBOX".into()], &tok, 1).unwrap(), Ok(2));
        let ids: Vec<i64> = next(&conn, a, 10).unwrap().iter().map(|q| q.ledger_id).collect();
        finish(&conn, a, state::STOPPED, None, 2).unwrap();
        record(&conn, a, &[(ids[0], outcome::MOVED), (ids[1], outcome::NOT_HERE)], 3).unwrap();
        let b = get(&conn, a).unwrap().unwrap();
        assert_eq!((b.state.as_str(), b.moved, b.skipped), (state::STOPPED, 1, 0));
        let p = preview(&conn, a).unwrap();
        assert_eq!((p.removed, p.verified), (1, 1));
    }
}
