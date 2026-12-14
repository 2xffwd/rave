//! Which old versions go: every version of the last 24 hours stays, then one
//! a day (the day's last) for 30 days, and of the older ones only those
//! among the file's [`KEEP_LAST`] newest. The current version, pinned
//! versions and conflict versions (a save from a stale copy, the only copy
//! of that edit) always stay, until the user deletes the file. Run by the
//! background sweep (`super::sweep`).

use super::db::VersionRow;

pub const DAY: i64 = 24 * 3600;
/// Every save kept this long.
pub const ALL_FOR: i64 = DAY;
/// Then one a day this long.
pub const DAILY_FOR: i64 = 30 * DAY;
/// Older versions are kept only among a file's newest this many.
pub const KEEP_LAST: usize = 20;
/// Days in the trash before an item is deleted for good.
pub const TRASH_DAYS: i64 = 30;

/// The ids of `versions` (one file's) that may go, given the current one.
pub fn prune_plan(versions: &[VersionRow], current: Option<i64>, now: i64) -> Vec<i64> {
    let mut sorted: Vec<&VersionRow> = versions.iter().collect();
    // Newest first (ids grow with time; several saves share a second).
    sorted.sort_by_key(|v| std::cmp::Reverse(v.id));
    let mut seen_days = std::collections::HashSet::new();
    let mut out = Vec::new();
    for (rank, v) in sorted.iter().enumerate() {
        let age = now - v.created_at;
        let daily = (ALL_FOR..DAILY_FOR).contains(&age);
        let day = v.created_at.div_euclid(DAY);
        let keep = Some(v.id) == current
            || v.pinned
            || v.conflict
            || age < ALL_FOR
            || (daily && !seen_days.contains(&day))
            || (age >= DAILY_FOR && rank < KEEP_LAST);
        // A kept version (the current or a pinned one too) is its day's.
        if keep && daily {
            seen_days.insert(day);
        }
        if !keep {
            out.push(v.id);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOW: i64 = 1_800_000_000 - 1_800_000_000 % DAY + 12 * 3600;

    fn v(id: i64, ago: i64) -> VersionRow {
        VersionRow {
            id,
            file_id: 1,
            sha256: String::new(),
            size: 0,
            created_at: NOW - ago,
            created_by: "web".into(),
            note: None,
            pinned: false,
            conflict: false,
            base_version_id: None,
        }
    }

    #[test]
    fn keeps_a_day_of_everything_then_one_a_day() {
        // Ten saves in the last hours, three yesterday, two the day before.
        let mut vs: Vec<VersionRow> = (0..10).map(|i| v(100 - i, i * 600)).collect();
        vs.extend([v(50, DAY + 3600), v(49, DAY + 7200), v(48, DAY + 10800)]);
        vs.extend([v(40, 2 * DAY + 3600), v(39, 2 * DAY + 7200)]);
        let gone = prune_plan(&vs, Some(100), NOW);
        // Of each earlier day only the newest stays.
        assert_eq!(gone, [49, 48, 39]);
    }

    #[test]
    fn old_versions_only_among_the_newest_twenty() {
        let mut vs: Vec<VersionRow> = (0..30).map(|i| v(1000 - i, DAILY_FOR + i * DAY)).collect();
        vs[29].pinned = true;
        let gone = prune_plan(&vs, Some(1000), NOW);
        // 20 newest stay, and the pinned one.
        assert_eq!(gone.len(), 9);
        assert!(!gone.contains(&(1000 - 29)));
        assert!(gone.iter().all(|id| *id <= 1000 - 20));
    }

    #[test]
    fn conflict_versions_always_stay() {
        // Current 10:00, a stale save 10:05 (conflict), a normal save 10:10; a day later.
        let mut vs = vec![v(3, DAY + 600), v(2, DAY + 900), v(1, DAY + 1200)];
        vs[1].conflict = true;
        assert_eq!(prune_plan(&vs, Some(3), NOW), [1]);
        // And long after, beyond the newest twenty.
        let mut vs: Vec<VersionRow> = (0..30).map(|i| v(1000 - i, DAILY_FOR + i * DAY)).collect();
        vs[25].conflict = true;
        assert!(!prune_plan(&vs, Some(1000), NOW).contains(&(1000 - 25)));
    }

    #[test]
    fn the_current_version_always_stays() {
        let vs = vec![v(2, DAY + 100), v(1, DAY + 50)];
        assert_eq!(prune_plan(&vs, Some(1), NOW), Vec::<i64>::new(), "both: newest of the day, and current");
        let vs = vec![v(3, DAY + 10), v(2, DAY + 100), v(1, DAY + 50)];
        assert_eq!(prune_plan(&vs, Some(1), NOW), [2]);
    }
}
