//! What changed on a shared board since the user last looked (#65, #66;
//! docs/tasks.md "Changes since you last looked").
//!
//! - **Kept as it comes** (`board_changes`, V136): when a card's state event
//!   from someone else goes into the projection ([`note_state`]: made,
//!   assigned to the user, moved, other fields changed) and when someone
//!   else's comment on it arrives ([`note_comment`]), a row is noted, one per
//!   card and kind (a move keeps the column the card left first; moved back
//!   there, it is no move) and one per comment. "Someone else" is another
//!   member, or an MCP agent working with the user's own account: its card
//!   changes carry [`super::shared::VIA_KEY`] and its comments
//!   [`super::comments::VIA_KEY`]. The user's own changes are never noted.
//! - **Seen:** opening a card takes its rows away ([`card_seen`]); *Mark all
//!   as seen* takes the board's and sets its `seen_at` ([`board_seen`]). It
//!   is the server's, so every device shows the same. Comments the sync
//!   brings late (older than a few minutes) count only when newer than
//!   `seen_at`, so a board's history is no news when it first comes.
//! - **Visits:** when the user last had the board open ([`visit`],
//!   `board_visits`, V138), for the activity log's "since your last visit"
//!   divider; unlike `seen_at` it needs no *Mark all as seen*.
//! - **Shown:** each card's [`CardChange`] on its task ([`attach`]), and per
//!   board the number of changed cards on it ([`changed_count`]; the Tasks
//!   icon adds them up).

// Comments are noted by `crate::matrix::board_comments` (feature `matrix`).
#![cfg_attr(not(feature = "matrix"), allow(dead_code))]

use std::collections::{HashMap, HashSet};

use rusqlite::{params, Connection, OptionalExtension};
use serde::Serialize;
use serde_json::{Map, Value};

use super::shared::{read_card, CardRead, Place, StateEvent, CARD_EVENT, PLACE_EVENT, VIA_KEY};
use super::store::sql;

/// New comments noted per card at most (shown as "99+").
pub const MAX_COMMENTS: i64 = 99;

/// What someone else changed on a card since the user last looked.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct CardChange {
    /// Made since.
    pub new: bool,
    /// Assigned to the user.
    pub assigned: bool,
    /// Moved: the column (id) it was in before.
    pub moved_from: Option<String>,
    /// New comments.
    pub comments: i64,
    /// Other fields changed (title, notes, due date, priority, labels,
    /// milestone, links, other assignees).
    pub edited: bool,
    /// Who made the latest of these changes (Matrix ID); `agent`: an MCP
    /// agent with the user's own account.
    pub by: String,
    pub agent: bool,
    /// When (ms).
    pub at: i64,
}

fn now_ms() -> i64 {
    chrono::Utc::now().timestamp_millis()
}

/// The user's Matrix ID on a shared board; `None`: not a shared board.
fn me(conn: &Connection, list_id: i64) -> Result<Option<String>, String> {
    conn.query_row("SELECT user_id FROM board_rooms WHERE list_id = ?1", [list_id], |r| r.get(0)).optional().map_err(sql)
}

/// Whether an event's content says an MCP agent made it.
fn agent_mark(content: &Value) -> bool {
    content.get(VIA_KEY).and_then(Value::as_str) == Some("agent")
}

/// When the user last marked the board as seen (noted now when not yet).
pub fn seen_at(conn: &Connection, list_id: i64) -> Result<i64, String> {
    conn.execute("INSERT OR IGNORE INTO board_seen (list_id, seen_at) VALUES (?1, ?2)", params![list_id, now_ms()]).map_err(sql)?;
    conn.query_row("SELECT seen_at FROM board_seen WHERE list_id = ?1", [list_id], |r| r.get(0)).map_err(sql)
}

fn put(conn: &Connection, list_id: i64, card: &str, kind: &str, ev: &StateEvent, agent: bool) -> Result<(), String> {
    conn.execute(
        "INSERT INTO board_changes (list_id, card_id, kind, by, agent, ts) VALUES (?1, ?2, ?3, ?4, ?5, ?6)
         ON CONFLICT (list_id, card_id, kind, ref) DO UPDATE SET by = excluded.by, agent = excluded.agent, ts = MAX(board_changes.ts, excluded.ts)",
        params![list_id, card, kind, ev.sender, agent as i64, ev.ts],
    )
    .map_err(sql)?;
    Ok(())
}

/// A card's rows go (deleted, or seen).
fn forget_card(conn: &Connection, list_id: i64, card: &str) -> Result<usize, String> {
    conn.execute("DELETE FROM board_changes WHERE list_id = ?1 AND card_id = ?2", params![list_id, card]).map_err(sql)
}

/// A card's state event going into the projection (`before`: the content
/// held until now, `{}` for none): someone else's change is noted. Call it
/// in the transaction that holds the event.
pub fn note_state(conn: &Connection, list_id: i64, ev: &StateEvent, before: &Map<String, Value>) -> Result<(), String> {
    if ev.kind != CARD_EVENT && ev.kind != PLACE_EVENT {
        return Ok(());
    }
    let Some(me) = me(conn, list_id)? else { return Ok(()) };
    let card = ev.state_key.as_str();
    let agent = agent_mark(&ev.content);
    let others = ev.sender != me || agent;
    if ev.kind == CARD_EVENT {
        let CardRead::Card(after) = read_card(&ev.content) else {
            // Deleted (or unreadable): nothing left to show.
            forget_card(conn, list_id, card)?;
            return Ok(());
        };
        if !others {
            return Ok(());
        }
        let CardRead::Card(prev) = read_card(&Value::Object(before.clone())) else { return put(conn, list_id, card, "created", ev, agent) };
        let mine = |v: &[String]| v.contains(&me);
        if !me.is_empty() && mine(&after.assignees) && !mine(&prev.assignees) {
            put(conn, list_id, card, "assigned", ev, agent)?;
        }
        let rest = |v: &[String]| v.iter().filter(|a| **a != me).cloned().collect::<Vec<_>>();
        let edited = prev.title != after.title
            || prev.notes != after.notes
            || prev.due != after.due
            || prev.priority != after.priority
            || prev.labels != after.labels
            || prev.milestone != after.milestone
            || prev.links != after.links
            || rest(&prev.assignees) != rest(&after.assignees)
            || (mine(&prev.assignees) && !mine(&after.assignees));
        if edited {
            put(conn, list_id, card, "edited", ev, agent)?;
        }
        return Ok(());
    }
    if !others || before.is_empty() {
        return Ok(());
    }
    let (b, a) = (Place::read(&Value::Object(before.clone())), Place::read(&ev.content));
    if b.column.is_empty() || a.column.is_empty() || a.column == b.column {
        return Ok(());
    }
    let from: Option<Option<String>> = conn
        .query_row("SELECT from_column FROM board_changes WHERE list_id = ?1 AND card_id = ?2 AND kind = 'moved'", params![list_id, card], |r| r.get(0))
        .optional()
        .map_err(sql)?;
    match from {
        // Back where the user last saw it: no move.
        Some(Some(f)) if f == a.column => {
            conn.execute("DELETE FROM board_changes WHERE list_id = ?1 AND card_id = ?2 AND kind = 'moved'", params![list_id, card]).map_err(sql)?;
        }
        Some(_) => put(conn, list_id, card, "moved", ev, agent)?,
        None => {
            conn.execute(
                "INSERT INTO board_changes (list_id, card_id, kind, from_column, by, agent, ts) VALUES (?1, ?2, 'moved', ?3, ?4, ?5, ?6)",
                params![list_id, card, b.column, ev.sender, agent as i64, ev.ts],
            )
            .map_err(sql)?;
        }
    }
    Ok(())
}

/// A comment that arrived on a card.
#[derive(Debug, Clone, Copy)]
pub struct Comment<'a> {
    pub event_id: &'a str,
    pub sender: &'a str,
    /// It carries the agent mark.
    pub agent: bool,
    /// origin_server_ts (ms).
    pub ts: i64,
    /// It came just now; else it counts only when newer than the board's
    /// `seen_at`.
    pub live: bool,
}

/// A comment on a card arrived; returns whether it was noted.
pub fn note_comment(conn: &Connection, list_id: i64, card: &str, c: Comment<'_>) -> Result<bool, String> {
    let Some(me) = me(conn, list_id)? else { return Ok(false) };
    if c.sender == me && !c.agent {
        return Ok(false);
    }
    if !c.live && c.ts <= seen_at(conn, list_id)? {
        return Ok(false);
    }
    let n: i64 = conn
        .query_row("SELECT COUNT(*) FROM board_changes WHERE list_id = ?1 AND card_id = ?2 AND kind = 'comment'", params![list_id, card], |r| r.get(0))
        .map_err(sql)?;
    if n >= MAX_COMMENTS {
        return Ok(false);
    }
    let added = conn
        .execute(
            "INSERT OR IGNORE INTO board_changes (list_id, card_id, kind, ref, by, agent, ts) VALUES (?1, ?2, 'comment', ?3, ?4, ?5, ?6)",
            params![list_id, card, c.event_id, c.sender, c.agent as i64, c.ts],
        )
        .map_err(sql)?;
    Ok(added > 0)
}

/// A redacted comment is no news any more; `true` when it was.
pub fn forget_event(conn: &Connection, list_id: i64, event_id: &str) -> Result<bool, String> {
    Ok(conn.execute("DELETE FROM board_changes WHERE list_id = ?1 AND kind = 'comment' AND ref = ?2", params![list_id, event_id]).map_err(sql)? > 0)
}

/// The user opened a card: its changes are seen. Returns its board when
/// there were any.
pub fn card_seen(conn: &Connection, task_id: &str) -> Result<Option<i64>, String> {
    let at: Option<(i64, String)> =
        conn.query_row("SELECT list_id, card_id FROM board_cards WHERE task_id = ?1", [task_id], |r| Ok((r.get(0)?, r.get(1)?))).optional().map_err(sql)?;
    let Some((list, card)) = at else { return Ok(None) };
    Ok((forget_card(conn, list, &card)? > 0).then_some(list))
}

/// *Mark all as seen*: every change on the board is seen, from now on.
/// `false`: not a shared board.
pub fn board_seen(conn: &Connection, list_id: i64) -> Result<bool, String> {
    if me(conn, list_id)?.is_none() {
        return Ok(false);
    }
    conn.execute("DELETE FROM board_changes WHERE list_id = ?1", [list_id]).map_err(sql)?;
    conn.execute(
        "INSERT INTO board_seen (list_id, seen_at) VALUES (?1, ?2) ON CONFLICT (list_id) DO UPDATE SET seen_at = excluded.seen_at",
        params![list_id, now_ms()],
    )
    .map_err(sql)?;
    Ok(true)
}

/// The user has the board open (`at`, ms): noted as the last visit. Returns
/// the visit before (`None` inside: the first), for the activity log's
/// "since your last visit" divider; `None`: not a shared board. The time is
/// the server's, so every device agrees; it never goes back.
pub fn visit(conn: &Connection, list_id: i64, at: i64) -> Result<Option<Option<i64>>, String> {
    if me(conn, list_id)?.is_none() {
        return Ok(None);
    }
    let previous: Option<i64> = conn.query_row("SELECT visited_at FROM board_visits WHERE list_id = ?1", [list_id], |r| r.get(0)).optional().map_err(sql)?;
    conn.execute(
        "INSERT INTO board_visits (list_id, visited_at) VALUES (?1, ?2)
         ON CONFLICT (list_id) DO UPDATE SET visited_at = MAX(board_visits.visited_at, excluded.visited_at)",
        params![list_id, at],
    )
    .map_err(sql)?;
    Ok(Some(previous))
}

/// [`visit`] now.
pub fn visit_now(conn: &Connection, list_id: i64) -> Result<Option<Option<i64>>, String> {
    visit(conn, list_id, now_ms())
}

/// Cards on the board (not archived) someone else changed since the user
/// last looked.
pub fn changed_count(conn: &Connection, list_id: i64) -> Result<i64, String> {
    conn.query_row(
        "SELECT COUNT(DISTINCT c.card_id) FROM board_changes c
         JOIN board_cards b ON b.list_id = c.list_id AND b.card_id = c.card_id
         JOIN tasks t ON t.id = b.task_id
         WHERE c.list_id = ?1 AND t.archived = 0",
        [list_id],
        |r| r.get(0),
    )
    .map_err(sql)
}

/// Fill in the tasks' `change` (cards of shared boards; one query per list).
pub fn attach(conn: &Connection, tasks: &mut [super::store::TaskView]) -> Result<(), String> {
    let lists: HashSet<i64> = tasks.iter().map(|t| t.list_id).collect();
    let mut st = conn
        .prepare_cached(
            "SELECT b.task_id, c.kind, c.from_column, c.by, c.agent, c.ts FROM board_changes c
             JOIN board_cards b ON b.list_id = c.list_id AND b.card_id = c.card_id
             WHERE c.list_id = ?1 AND b.task_id IS NOT NULL",
        )
        .map_err(sql)?;
    let mut found: HashMap<String, CardChange> = HashMap::new();
    for list in lists {
        let rows = st.query_map([list], |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?, r.get::<_, Option<String>>(2)?, r.get::<_, String>(3)?, r.get::<_, i64>(4)? != 0, r.get::<_, i64>(5)?))
        });
        for row in rows.map_err(sql)? {
            let (task, kind, from, by, agent, ts) = row.map_err(sql)?;
            let c = found.entry(task).or_default();
            match kind.as_str() {
                "created" => c.new = true,
                "assigned" => c.assigned = true,
                "moved" => c.moved_from = from,
                "comment" => c.comments += 1,
                _ => c.edited = true,
            }
            if ts >= c.at {
                (c.by, c.agent, c.at) = (by, agent, ts);
            }
        }
    }
    for t in tasks.iter_mut() {
        t.change = found.remove(&t.id);
    }
    Ok(())
}

#[cfg(test)]
#[path = "seen_tests.rs"]
mod tests;
