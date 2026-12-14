//! Settings and last run of "Empty Trash and Junk automatically" (V144, see
//! `crate::auto_empty`). One row per user; no row: both off.

use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};

/// The retention periods that can be chosen, in days.
pub const DAYS: [u32; 5] = [7, 14, 30, 60, 90];

/// The daily job runs again this long after its last run.
pub const EVERY: i64 = 24 * 60 * 60;
/// After a run in which a folder failed: tried again this soon.
pub const RETRY: i64 = 60 * 60;

/// What one folder's run did, as kept for Settings.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct FolderRun {
    /// `trash` or `junk`.
    pub kind: String,
    /// The folder it ran on (None: none found).
    pub folder: Option<String>,
    /// `ok`, `missing` (no such folder), `ambiguous` (more than one could be
    /// it), `unsafe` (the server cannot remove only these messages) or
    /// `failed` (see `error`).
    pub status: String,
    /// Messages deleted for good.
    pub removed: u32,
    /// What the age was counted from: `saved` (when it was put in the folder,
    /// SAVEDATE) or `date` (its received date). None: not looked at.
    pub by: Option<String>,
    pub error: Option<String>,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct Settings {
    pub trash_days: Option<u32>,
    pub junk_days: Option<u32>,
    pub last_run_at: Option<i64>,
    /// What the last run did per folder (empty before the first).
    pub last_result: Vec<FolderRun>,
}

/// Whether `days` may be stored (None: off).
pub fn valid_days(days: Option<u32>) -> bool {
    days.is_none_or(|d| DAYS.contains(&d))
}

/// Whether going from `old` to `new` days lets messages go sooner (turned on
/// or shortened): the case that needs a preview and runs at once.
pub fn tightened(old: Option<u32>, new: Option<u32>) -> bool {
    match (old, new) {
        (_, None) => false,
        (None, Some(_)) => true,
        (Some(o), Some(n)) => n < o,
    }
}

pub fn get(conn: &Connection) -> Result<Settings, String> {
    let row = conn
        .query_row("SELECT trash_days, junk_days, last_run_at, last_result FROM auto_empty WHERE id = 1", [], |r| {
            Ok((r.get::<_, Option<u32>>(0)?, r.get::<_, Option<u32>>(1)?, r.get::<_, Option<i64>>(2)?, r.get::<_, Option<String>>(3)?))
        })
        .optional()
        .map_err(|e| format!("Database error: {e}"))?;
    let Some((trash_days, junk_days, last_run_at, result)) = row else {
        return Ok(Settings { trash_days: None, junk_days: None, last_run_at: None, last_result: Vec::new() });
    };
    let last_result = result.and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default();
    Ok(Settings { trash_days, junk_days, last_run_at, last_result })
}

/// Store the periods. A folder turned on or shortened makes the job run at
/// the next sync (what the preview showed goes then, not a day later).
pub fn set(conn: &Connection, trash_days: Option<u32>, junk_days: Option<u32>) -> Result<Settings, String> {
    if !valid_days(trash_days) || !valid_days(junk_days) {
        return Err("Not a retention period".into());
    }
    let old = get(conn)?;
    let sooner = tightened(old.trash_days, trash_days) || tightened(old.junk_days, junk_days);
    conn.execute(
        "INSERT INTO auto_empty (id, trash_days, junk_days) VALUES (1, ?1, ?2)
         ON CONFLICT(id) DO UPDATE SET trash_days = ?1, junk_days = ?2,
             last_run_at = CASE WHEN ?3 THEN NULL ELSE last_run_at END",
        params![trash_days, junk_days, sooner],
    )
    .map_err(|e| format!("Database error: {e}"))?;
    get(conn)
}

/// Whether the daily job is due: something is on, and it has not run in a
/// day (an hour, when a folder failed last time), or never since a setting
/// was turned on or shortened.
pub fn is_due(conn: &Connection, now: i64) -> bool {
    conn.query_row(
        "SELECT last_run_at, last_failed FROM auto_empty WHERE id = 1 AND (trash_days IS NOT NULL OR junk_days IS NOT NULL)",
        [],
        |r| Ok((r.get::<_, Option<i64>>(0)?, r.get::<_, bool>(1)?)),
    )
    .optional()
    .ok()
    .flatten()
    // A last run in the future: the clock was ahead then and is right now.
    .is_some_and(|(last, failed)| last.is_none_or(|at| at > now || now - at >= if failed { RETRY } else { EVERY }))
}

/// Note a run (made with the periods `used`) and what it did per folder.
/// When the periods were changed while it ran, its time is not kept: a
/// folder turned on or shortened meanwhile still runs at the next sync.
pub fn record_run(conn: &Connection, at: i64, used: (Option<u32>, Option<u32>), result: &[FolderRun]) -> Result<(), String> {
    let failed = result.iter().any(|r| r.status == "failed");
    let json = serde_json::to_string(result).map_err(|e| e.to_string())?;
    conn.execute(
        "UPDATE auto_empty SET last_run_at = CASE WHEN trash_days IS ?4 AND junk_days IS ?5 THEN ?1 ELSE last_run_at END,
             last_failed = ?2, last_result = ?3 WHERE id = 1",
        params![at, failed, json, used.0, used.1],
    )
    .map_err(|e| format!("Database error: {e}"))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn conn() -> Connection {
        let mut conn = Connection::open_in_memory().unwrap();
        crate::auth::user_data::run_user_migrations(&mut conn).unwrap();
        conn
    }

    fn run(kind: &str, status: &str) -> FolderRun {
        FolderRun { kind: kind.into(), folder: Some("Trash".into()), status: status.into(), removed: 0, by: None, error: None }
    }

    #[test]
    fn off_unless_turned_on() {
        let c = conn();
        let s = get(&c).unwrap();
        assert_eq!((s.trash_days, s.junk_days, s.last_run_at), (None, None, None));
        assert!(!is_due(&c, 1_000_000));
        set(&c, None, None).unwrap();
        assert!(!is_due(&c, 1_000_000));
    }

    #[test]
    fn only_the_offered_periods() {
        let c = conn();
        assert!(set(&c, Some(8), None).is_err());
        assert!(set(&c, None, Some(0)).is_err());
        let s = set(&c, Some(7), Some(30)).unwrap();
        assert_eq!((s.trash_days, s.junk_days), (Some(7), Some(30)));
    }

    #[test]
    fn daily_and_sooner_after_a_failure_or_a_tighter_setting() {
        let c = conn();
        set(&c, Some(30), None).unwrap();
        assert!(is_due(&c, 1_000), "never run");
        record_run(&c, 1_000, (Some(30), None), &[run("trash", "ok")]).unwrap();
        assert!(!is_due(&c, 1_000 + EVERY - 1));
        assert!(is_due(&c, 1_000 + EVERY));
        record_run(&c, 1_000, (Some(30), None), &[run("trash", "failed")]).unwrap();
        assert!(!is_due(&c, 1_000 + RETRY - 1));
        assert!(is_due(&c, 1_000 + RETRY));
        assert_eq!(get(&c).unwrap().last_result[0].status, "failed");

        record_run(&c, 1_000, (Some(30), None), &[run("trash", "ok")]).unwrap();
        // Longer, or the other folder off: no earlier run.
        set(&c, Some(60), None).unwrap();
        assert!(!is_due(&c, 1_001));
        // Shorter, or the other folder turned on: at once.
        set(&c, Some(14), None).unwrap();
        assert!(is_due(&c, 1_001));
        record_run(&c, 1_000, (Some(14), None), &[]).unwrap();
        set(&c, Some(14), Some(90)).unwrap();
        assert!(is_due(&c, 1_001));
        // A last run in the future (the clock was ahead): due.
        record_run(&c, 1_000_000, (Some(14), Some(90)), &[]).unwrap();
        assert!(is_due(&c, 1_001));
        // Off: never.
        set(&c, None, None).unwrap();
        assert!(!is_due(&c, 1_000 + 10 * EVERY));
    }

    #[test]
    fn a_change_during_a_run_is_not_overwritten() {
        let c = conn();
        set(&c, Some(30), None).unwrap();
        record_run(&c, 1_000, (Some(30), None), &[]).unwrap();
        // A run starts with 30 days; meanwhile Junk is turned on.
        set(&c, Some(30), Some(7)).unwrap();
        record_run(&c, 2_000, (Some(30), None), &[run("trash", "ok")]).unwrap();
        let s = get(&c).unwrap();
        assert_eq!(s.last_run_at, None, "Junk still runs at the next sync");
        assert!(is_due(&c, 2_001));
        assert_eq!(s.last_result.len(), 1, "what the run did is still shown");
    }

    #[test]
    fn tightened_means_on_or_shorter() {
        assert!(tightened(None, Some(90)));
        assert!(tightened(Some(30), Some(7)));
        assert!(!tightened(Some(7), Some(30)));
        assert!(!tightened(Some(7), None));
        assert!(!tightened(None, None));
        assert!(!tightened(Some(30), Some(30)));
    }
}
