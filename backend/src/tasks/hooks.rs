//! Task changes for webhooks (`crate::webhooks::tasks`, docs/webhooks.md
//! "Task events"), in the store: before a task is written or removed, the
//! store notes how it was ([`touch`], table `task_hook_changes`, V126), in
//! the same transaction and only while one of the user's hooks takes a task
//! event. The dispatcher takes the notes once the user's tasks have been
//! quiet for a moment ([`take`]) and compares each task as it was with how
//! it is then, so the several writes of one change (a card drawn, then its
//! order and assignees) give one event and a change undone meanwhile none.
//!
//! Who made a change is the thread's [`Actor`]: the user ("me") unless the
//! caller says otherwise: a board member's Matrix ID for a change from the
//! room ([`super::shared::apply_live`]), `sync` for a CalDAV or Google sync,
//! or [`Actor::Quiet`] for loading a list or board for the first time and
//! sharing a list, which give no events at all.

use std::cell::RefCell;
use std::collections::HashMap;

use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};

use super::board::{Board, Held};
use super::store::{read_assignees, sql};

/// Who is changing tasks on this thread.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Actor {
    /// The user, in Rave.
    Me,
    /// A member of a shared board (Matrix ID; the user's own is "me").
    Member(String),
    /// Read from the board card when the events go out (a whole board read again).
    Board,
    /// A CalDAV or Google sync (another app changed it).
    Sync,
    /// No events (a list's first load, sharing a list).
    Quiet,
}

thread_local! {
    static ACTOR: RefCell<Actor> = const { RefCell::new(Actor::Me) };
}

/// Restores the thread's previous actor when dropped.
#[must_use]
pub struct Acting(Option<Actor>);

impl Drop for Acting {
    fn drop(&mut self) {
        if let Some(prev) = self.0.take() {
            ACTOR.with(|a| *a.borrow_mut() = prev);
        }
    }
}

/// Changes on this thread are `actor`'s until the guard is dropped.
pub fn acting(actor: Actor) -> Acting {
    Acting(Some(ACTOR.with(|a| a.replace(actor))))
}

fn actor() -> Actor {
    ACTOR.with(|a| a.borrow().clone())
}

/// What a task event compares and shows: the task as stored.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Snap {
    pub list_id: i64,
    pub title: String,
    pub notes: String,
    pub due: Option<String>,
    pub due_all_day: bool,
    pub priority: i64,
    pub completed: bool,
    pub status: Option<String>,
    /// X-RAVE-COLUMN, Google's column kept in Rave, or a shared card's column.
    pub column_id: Option<String>,
    pub order_key: String,
    pub archived: bool,
    pub assignees: Vec<String>,
    /// The task's label ids as stored; their names in a [`TaskChange`].
    #[serde(default)]
    pub labels: Vec<String>,
    /// The task's milestone id as stored; its name in a [`TaskChange`].
    #[serde(default)]
    pub milestone: Option<String>,
    /// The links the task stores (`super::links`); by card number in a
    /// [`TaskChange`].
    #[serde(default)]
    pub links: Vec<super::links::Stored>,
}

const SNAP_SQL: &str =
    "SELECT list_id, title, notes, due, due_all_day, priority, completed, status, column_id, order_key, archived, assignees, labels, milestone, links FROM tasks WHERE id = ?1";

pub fn snap(conn: &Connection, task_id: &str) -> Result<Option<Snap>, String> {
    conn.query_row(SNAP_SQL, [task_id], |r| {
        Ok(Snap {
            list_id: r.get(0)?,
            title: r.get(1)?,
            notes: r.get(2)?,
            due: r.get(3)?,
            due_all_day: r.get::<_, i64>(4)? != 0,
            priority: r.get(5)?,
            completed: r.get::<_, i64>(6)? != 0,
            status: r.get(7)?,
            column_id: r.get(8)?,
            order_key: r.get(9)?,
            archived: r.get::<_, i64>(10)? != 0,
            assignees: read_assignees(&r.get::<_, String>(11)?),
            labels: serde_json::from_str(&r.get::<_, String>(12)?).unwrap_or_default(),
            milestone: r.get(13)?,
            links: super::links::read_stored(&r.get::<_, String>(14)?),
        })
    })
    .optional()
    .map_err(sql)
}

/// Whether one of the user's enabled hooks takes a task event (false when
/// the tables are missing, as in an old copy being opened).
pub fn wanted(conn: &Connection) -> bool {
    conn.query_row("SELECT EXISTS (SELECT 1 FROM webhooks WHERE enabled = 1 AND (' ' || events || ' ') LIKE '% task.%')", [], |r| r.get::<_, i64>(0))
        .map(|n| n != 0)
        .unwrap_or(false)
}

/// Note a task before it is written or removed (`list_id`: its list when
/// it is new). Call it inside the write's transaction, before the write.
/// A note that cannot be written is logged: it never fails the write.
pub fn touch(conn: &Connection, task_id: &str, list_id: Option<i64>) -> Result<(), String> {
    if let Err(e) = note(conn, task_id, list_id) {
        tracing::warn!(error = %e, "Task change not noted for webhooks");
    }
    Ok(())
}

fn note(conn: &Connection, task_id: &str, list_id: Option<i64>) -> Result<(), String> {
    let who = actor();
    if who == Actor::Quiet || !wanted(conn) {
        return Ok(());
    }
    let before = snap(conn, task_id)?;
    let Some(list) = before.as_ref().map(|s| s.list_id).or(list_id) else { return Ok(()) };
    let by = match who {
        Actor::Me => "me".to_string(),
        Actor::Sync => "sync".to_string(),
        Actor::Board => String::new(),
        Actor::Member(m) => {
            let me: Option<String> = conn.query_row("SELECT user_id FROM board_rooms WHERE list_id = ?1", [list], |r| r.get(0)).optional().map_err(sql)?;
            if me.as_deref() == Some(m.as_str()) { "me".to_string() } else { m }
        }
        Actor::Quiet => unreachable!(),
    };
    let before = before.map(|s| serde_json::to_string(&s).unwrap_or_default());
    let now = chrono::Utc::now().timestamp();
    conn.execute(
        "INSERT INTO task_hook_changes (task_id, list_id, before, by, first_at, last_at) VALUES (?1, ?2, ?3, ?4, ?5, ?5)
         ON CONFLICT (task_id) DO UPDATE SET by = excluded.by, last_at = excluded.last_at",
        params![task_id, list, before, by, now],
    )
    .map_err(sql)?;
    crate::webhooks::task_touched(conn);
    Ok(())
}

/// [`touch`] for a synced task known by its href.
pub fn touch_href(conn: &Connection, list_id: i64, href: &str) -> Result<(), String> {
    if actor() == Actor::Quiet || !wanted(conn) {
        return Ok(());
    }
    let id: Option<String> = conn.query_row("SELECT id FROM tasks WHERE list_id = ?1 AND href = ?2", params![list_id, href], |r| r.get(0)).optional().unwrap_or(None);
    match id {
        Some(id) => touch(conn, &id, Some(list_id)),
        None => Ok(()),
    }
}

/// Whether a synced list is being loaded for the first time (nothing of it
/// stored yet): its tasks give no events.
pub fn first_sync(conn: &Connection, list_id: i64) -> Result<bool, String> {
    conn.query_row(
        "SELECT sync_token IS NULL AND ctag IS NULL AND NOT EXISTS (SELECT 1 FROM tasks WHERE list_id = ?1) FROM task_lists WHERE id = ?1",
        [list_id],
        |r| r.get::<_, i64>(0),
    )
    .optional()
    .map_err(sql)
    .map(|v| v.unwrap_or(0) != 0)
}

/// Whether changes wait to be taken (a restart picks them up).
pub fn has_changes(conn: &Connection) -> bool {
    conn.query_row("SELECT EXISTS (SELECT 1 FROM task_hook_changes)", [], |r| r.get::<_, i64>(0)).map(|n| n != 0).unwrap_or(false)
}

// ---------------------------------------------------------------------------
// Taking the changes
// ---------------------------------------------------------------------------

/// What happened to a task.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Created,
    Updated,
    /// Marked done (an update that completes it).
    Completed,
    Deleted,
}

/// A board column as an event shows it.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ColumnRef {
    pub id: String,
    /// The column's name; a column named after its role: the role's English name.
    pub name: String,
    pub role: Option<String>,
}

/// A list as an event shows it.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ListRef {
    pub id: i64,
    pub name: String,
    /// local | caldav | google | matrix
    pub kind: String,
    /// A shared board's room.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub room: Option<String>,
}

/// One task's change since the notes began.
#[derive(Debug, Clone, PartialEq)]
pub struct TaskChange {
    pub task_id: String,
    pub kind: Kind,
    /// "me", "sync", a Matrix ID, or `None` when Rave cannot tell.
    pub by: Option<String>,
    pub list: ListRef,
    /// The task now (as it was, when deleted).
    pub task: Snap,
    pub column: Option<ColumnRef>,
    /// What changed (updates only), in a fixed order: title, notes, due,
    /// priority, column, position, assignees, labels, milestone, links,
    /// completed, archived, list.
    pub changes: Vec<&'static str>,
    /// The task before (updates only).
    pub previous: Option<Snap>,
    pub previous_column: Option<ColumnRef>,
    /// Unix seconds of the last change.
    pub at: i64,
}

/// The English name of a role column without a name of its own.
fn role_label(role: Option<&str>) -> &'static str {
    match role {
        Some("todo") => "To do",
        Some("in_progress") => "In progress",
        Some("done") => "Done",
        Some("cancelled") => "Cancelled",
        _ => "",
    }
}

struct ListInfo {
    list: ListRef,
    board: Board,
    google: bool,
    me: Option<String>,
}

fn list_info(conn: &Connection, list_id: i64) -> Result<Option<ListInfo>, String> {
    conn.query_row(
        "SELECT l.name, l.kind, l.board, r.room_id, r.user_id FROM task_lists l LEFT JOIN board_rooms r ON r.list_id = l.id WHERE l.id = ?1",
        [list_id],
        |r| {
            let kind: String = r.get(1)?;
            Ok(ListInfo {
                google: kind == "google",
                list: ListRef { id: list_id, name: r.get(0)?, kind, room: r.get(3)? },
                board: Board::read(r.get::<_, Option<String>>(2)?.as_deref()),
                me: r.get(4)?,
            })
        },
    )
    .optional()
    .map_err(sql)
}

/// A task's labels and milestone by the names its list gives them now (ids
/// the list no longer has are left out), so a renamed label is no change;
/// its links by the other card's number (ones naming no task of the list
/// by UID left out).
fn named(conn: &Connection, info: &ListInfo, s: &mut Snap) -> Result<(), String> {
    let marks = super::marks::Marks::of(&info.board);
    s.labels = s.labels.iter().filter_map(|id| marks.label(id).map(|l| l.name.clone())).collect();
    s.milestone = s.milestone.as_deref().and_then(|id| marks.milestone(id).map(|m| m.name.clone()));
    let mut st = conn.prepare_cached("SELECT number FROM tasks WHERE list_id = ?1 AND uid = ?2 AND number IS NOT NULL LIMIT 1").map_err(sql)?;
    let mut links = Vec::with_capacity(s.links.len());
    for l in &s.links {
        let card = match (&l.uid, l.card) {
            (Some(u), _) => st.query_row(params![info.list.id, u], |r| r.get::<_, i64>(0)).optional().map_err(sql)?,
            (None, c) => c,
        };
        if let Some(card) = card {
            links.push(super::links::Stored { kind: l.kind.clone(), card: Some(card), uid: None });
        }
    }
    s.links = links;
    Ok(())
}

fn column_of(info: &ListInfo, s: &Snap) -> Option<ColumnRef> {
    let held = Held::of(s.status.as_deref(), s.completed, info.google);
    let i = info.board.column_for(held, s.column_id.as_deref(), info.google)?;
    let c = &info.board.columns[i];
    let name = if c.name.trim().is_empty() { role_label(c.role.as_deref()).to_string() } else { c.name.clone() };
    Some(ColumnRef { id: c.id.clone(), name, role: c.role.clone() })
}

/// What changed between two copies of a task, in a fixed order.
pub fn changed_fields(a: &Snap, b: &Snap, col_a: Option<&ColumnRef>, col_b: Option<&ColumnRef>) -> Vec<&'static str> {
    let mut out = Vec::new();
    if a.title != b.title {
        out.push("title");
    }
    if a.notes != b.notes {
        out.push("notes");
    }
    if a.due != b.due || a.due_all_day != b.due_all_day {
        out.push("due");
    }
    if a.priority != b.priority {
        out.push("priority");
    }
    let moved = col_a.map(|c| &c.id) != col_b.map(|c| &c.id);
    if moved {
        out.push("column");
    } else if a.order_key != b.order_key {
        out.push("position");
    }
    if a.assignees != b.assignees {
        out.push("assignees");
    }
    if a.labels != b.labels {
        out.push("labels");
    }
    if a.milestone != b.milestone {
        out.push("milestone");
    }
    if a.links != b.links {
        out.push("links");
    }
    if a.completed != b.completed {
        out.push("completed");
    }
    if a.archived != b.archived {
        out.push("archived");
    }
    if a.list_id != b.list_id {
        out.push("list");
    }
    out
}

/// Take every noted change (they are removed) and compare: one
/// [`TaskChange`] per task that really changed. Inside the caller's
/// transaction when one is open (the changes go only when what is made of
/// them is stored too), else in one of its own.
pub fn take(conn: &Connection) -> Result<Vec<TaskChange>, String> {
    if !has_changes(conn) {
        return Ok(Vec::new());
    }
    crate::db::write_atomic(conn, take_in)
}

fn take_in(tx: &Connection) -> Result<Vec<TaskChange>, String> {
    let rows: Vec<(String, i64, Option<String>, String, i64)> = {
        let mut st = tx.prepare("SELECT task_id, list_id, before, by, last_at FROM task_hook_changes ORDER BY first_at, task_id").map_err(sql)?;
        st.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?))).map_err(sql)?.collect::<Result<_, _>>().map_err(sql)?
    };
    tx.execute("DELETE FROM task_hook_changes", []).map_err(sql)?;
    let mut lists: HashMap<i64, Option<ListInfo>> = HashMap::new();
    let mut out = Vec::new();
    for (task_id, list_id, before, by, at) in rows {
        let before: Option<Snap> = before.and_then(|b| serde_json::from_str(&b).ok());
        let after = snap(&tx, &task_id)?;
        let list_now = after.as_ref().map_or(list_id, |s| s.list_id);
        for l in [list_now, before.as_ref().map_or(list_now, |s| s.list_id)] {
            if let std::collections::hash_map::Entry::Vacant(e) = lists.entry(l) {
                e.insert(list_info(&tx, l)?);
            }
        }
        let Some(info) = lists.get(&list_now).and_then(Option::as_ref) else { continue };
        let mut before = before;
        if let Some(b) = before.as_mut() {
            named(&tx, lists.get(&b.list_id).and_then(Option::as_ref).unwrap_or(info), b)?;
        }
        let mut after = after;
        if let Some(a) = after.as_mut() {
            named(&tx, info, a)?;
        }
        let by = if by.is_empty() {
            // A whole board read again: the card's last writer.
            let who: Option<String> = tx
                .query_row("SELECT updated_by FROM board_cards WHERE task_id = ?1", [&task_id], |r| r.get(0))
                .optional()
                .map_err(sql)?
                .flatten();
            who.filter(|w| !w.is_empty()).map(|w| if info.me.as_deref() == Some(w.as_str()) { "me".to_string() } else { w })
        } else {
            Some(by)
        };
        let change = match (before, after) {
            (None, None) => continue,
            (None, Some(now)) => TaskChange {
                task_id,
                kind: Kind::Created,
                by,
                list: info.list.clone(),
                column: column_of(info, &now),
                task: now,
                changes: Vec::new(),
                previous: None,
                previous_column: None,
                at,
            },
            (Some(was), None) => TaskChange {
                task_id,
                kind: Kind::Deleted,
                by,
                list: info.list.clone(),
                column: column_of(info, &was),
                task: was,
                changes: Vec::new(),
                previous: None,
                previous_column: None,
                at,
            },
            (Some(was), Some(now)) => {
                let was_info = lists.get(&was.list_id).and_then(Option::as_ref).unwrap_or(info);
                let (col_was, col_now) = (column_of(was_info, &was), column_of(info, &now));
                let changes = changed_fields(&was, &now, col_was.as_ref(), col_now.as_ref());
                if changes.is_empty() {
                    continue;
                }
                let kind = if !was.completed && now.completed { Kind::Completed } else { Kind::Updated };
                TaskChange { task_id, kind, by, list: info.list.clone(), column: col_now, task: now, changes, previous: Some(was), previous_column: col_was, at }
            }
        };
        out.push(change);
    }
    Ok(out)
}

#[cfg(test)]
#[path = "hooks_tests.rs"]
mod tests;
