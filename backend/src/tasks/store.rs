//! Tasks in the user's database (`task_lists`, `tasks`, V103): lists and
//! tasks as the API shows them, Rave's own lists, what a sync stores, and
//! detaching (a synced list kept as a list of Rave's own).
//!
//! Every function here takes tasks already read ([`vtodo::parse`]): parsing
//! happens before a transaction starts, never inside one.

use std::collections::HashMap;

use rusqlite::{params, Connection, OptionalExtension};
use serde::Serialize;

use super::vtodo::{self, Todo};
use crate::calendar::reminders::DueReminder;

/// Lists of Rave's own per user.
pub const MAX_LOCAL_LISTS: i64 = 100;
/// Tasks kept per list (local or synced).
pub const MAX_TASKS_PER_LIST: i64 = 20_000;
/// Raw tasks kept per account (all its lists).
pub const MAX_SOURCE_BYTES: i64 = 50 * 1024 * 1024;
pub const MAX_LIST_NAME_CHARS: usize = 200;
/// Lists an account's listing gives at most (CalDAV and Google): a listing
/// that long may have been cut, so it detaches nothing.
pub const MAX_LISTED: usize = 100;
/// Raw tasks kept in lists that came from an account (detached), all of
/// them together.
pub const MAX_DETACHED_BYTES: i64 = 4 * MAX_SOURCE_BYTES;

pub fn sql(e: rusqlite::Error) -> String {
    e.to_string()
}

/// [`crate::db::write_tx`] with the tasks' error type.
pub fn write_tx(conn: &Connection) -> Result<rusqlite::Transaction<'_>, String> {
    crate::db::write_tx(conn).map_err(sql)
}

/// The user as the assignee of a task in a list that is not shared (V122).
pub const ME: &str = "me";

/// A task's `assignees` column (a JSON array of strings).
pub fn read_assignees(s: &str) -> Vec<String> {
    serde_json::from_str(s).unwrap_or_default()
}

// ---------------------------------------------------------------------------
// Views
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct Features {
    pub priority: bool,
    pub due_time: bool,
    pub reminders: bool,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct ListView {
    pub id: i64,
    pub name: String,
    pub color: String,
    /// local | caldav | google
    pub kind: String,
    pub account_id: Option<i64>,
    /// The account's name (CalDAV) or address (Google).
    pub account: Option<String>,
    pub can_write: bool,
    /// Open tasks.
    pub open: i64,
    /// Came from an account and was kept when it went away.
    pub detached: bool,
    /// What the list can hold (Google Tasks: a title, notes, a due date and subtasks only).
    pub features: Features,
    /// What it opens as: list | board.
    pub view: String,
    /// A shared board (kind `matrix`): the room and the user's role.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub shared: Option<super::shared::SharedView>,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct MailView {
    pub folder: Option<String>,
    pub uid: Option<u32>,
    pub message_id: Option<String>,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct TaskView {
    pub id: String,
    pub list_id: i64,
    pub uid: String,
    pub title: String,
    pub notes: String,
    pub due: Option<String>,
    pub due_all_day: bool,
    pub due_zone: Option<String>,
    pub priority: i64,
    pub completed: bool,
    pub completed_at: Option<String>,
    /// The parent's Rave id (same list).
    pub parent_id: Option<String>,
    pub reminder_minutes: Option<i64>,
    pub mail: Option<MailView>,
    pub created_at: Option<String>,
    pub updated_at: Option<String>,
    pub can_write: bool,
    pub position: i64,
    /// Who it is assigned to: Matrix IDs on a shared board, else "me" or
    /// no one.
    pub assignees: Vec<String>,
    /// Assigned to the user (on a shared board: their Matrix ID there).
    pub assigned_to_me: bool,
    /// The card's number on its list's board (#12).
    pub number: Option<i64>,
    /// Label ids (the list's board defines them; `super::marks`).
    pub labels: Vec<String>,
    /// The milestone's id.
    pub milestone: Option<String>,
    /// Links to other cards of the list, both sides (`super::links`).
    pub links: Vec<super::links::LinkView>,
    /// Blocked by a card that is not done.
    pub blocked: bool,
    /// Comments on it (deleted ones not counted; `super::comments::attach`).
    pub comment_count: i64,
    /// When the newest of them was written (RFC 3339, UTC).
    pub last_comment_at: Option<String>,
    /// A shared card someone else changed since the user last looked
    /// (`super::seen`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub change: Option<super::seen::CardChange>,
}

const LIST_SQL: &str = "SELECT l.id, l.name, l.color, l.kind, l.source_id,
        CASE l.kind WHEN 'caldav' THEN (SELECT s.name FROM cal_sources s WHERE s.id = l.source_id)
                    WHEN 'google' THEN (SELECT g.email FROM google_accounts g WHERE g.id = l.source_id)
                    WHEN 'matrix' THEN (SELECT r.user_id FROM board_rooms r WHERE r.list_id = l.id) END,
        l.can_write, (SELECT COUNT(*) FROM tasks t WHERE t.list_id = l.id AND t.completed = 0), l.detached, l.view_mode
     FROM task_lists l";

fn row_to_list(r: &rusqlite::Row<'_>) -> rusqlite::Result<ListView> {
    let kind: String = r.get(3)?;
    let google = kind == "google";
    Ok(ListView {
        id: r.get(0)?,
        name: r.get(1)?,
        color: r.get(2)?,
        account_id: r.get(4)?,
        account: r.get(5)?,
        can_write: r.get::<_, i64>(6)? != 0,
        open: r.get(7)?,
        detached: r.get::<_, i64>(8)? != 0,
        features: Features { priority: !google, due_time: !google, reminders: !google },
        view: r.get(9)?,
        shared: None,
        kind,
    })
}

/// The lists shown in the Tasks view: Rave's own (a default one is made when
/// there is none), then each account's synced lists.
pub fn lists(conn: &Connection) -> Result<Vec<ListView>, String> {
    ensure_default_list(conn)?;
    let mut st = conn
        .prepare(&format!(
            "{LIST_SQL} WHERE l.kind = 'local'
                OR (l.enabled = 1 AND l.kind = 'caldav' AND EXISTS (SELECT 1 FROM cal_sources s WHERE s.id = l.source_id AND s.tasks = 1))
                OR (l.enabled = 1 AND l.kind = 'google' AND EXISTS (SELECT 1 FROM google_accounts g WHERE g.id = l.source_id AND g.tasks = 1))
                OR l.kind = 'matrix'
             ORDER BY l.kind = 'local' DESC, l.kind, l.source_id, l.position, l.name COLLATE NOCASE, l.id"
        ))
        .map_err(sql)?;
    let mut lists: Vec<ListView> = st.query_map([], row_to_list).map_err(sql)?.collect::<Result<_, _>>().map_err(sql)?;
    for l in lists.iter_mut().filter(|l| l.kind == "matrix") {
        l.shared = super::shared::shared_view(conn, l.id)?;
    }
    Ok(lists)
}

pub fn list(conn: &Connection, id: i64) -> Result<Option<ListView>, String> {
    let mut l = conn.query_row(&format!("{LIST_SQL} WHERE l.id = ?1"), [id], row_to_list).optional().map_err(sql)?;
    if let Some(l) = l.as_mut().filter(|l| l.kind == "matrix") {
        l.shared = super::shared::shared_view(conn, l.id)?;
    }
    Ok(l)
}

/// The default list of Rave's own, made when the user has none.
pub fn ensure_default_list(conn: &Connection) -> Result<i64, String> {
    if let Some(id) = conn.query_row("SELECT id FROM task_lists WHERE kind = 'local' ORDER BY detached, position, id LIMIT 1", [], |r| r.get(0)).optional().map_err(sql)? {
        return Ok(id);
    }
    conn.execute("INSERT INTO task_lists (kind, name, color) VALUES ('local', 'Tasks', 'blue')", []).map_err(sql)?;
    Ok(conn.last_insert_rowid())
}

pub fn check_color(color: &str) -> Result<(), &'static str> {
    if crate::calendar::store::PALETTE.iter().any(|(n, _)| *n == color) { Ok(()) } else { Err("color") }
}

pub fn clean_list_name(name: &str) -> Option<String> {
    let n: String = name.trim().chars().filter(|c| !c.is_control()).take(MAX_LIST_NAME_CHARS).collect();
    Some(n).filter(|n| !n.is_empty())
}

pub fn create_local_list(conn: &Connection, name: &str, color: &str) -> Result<Option<i64>, String> {
    let n: i64 = conn.query_row("SELECT COUNT(*) FROM task_lists WHERE kind = 'local'", [], |r| r.get(0)).map_err(sql)?;
    if n >= MAX_LOCAL_LISTS {
        return Ok(None);
    }
    let pos: i64 = conn.query_row("SELECT COALESCE(MAX(position), 0) + 1 FROM task_lists WHERE kind = 'local'", [], |r| r.get(0)).map_err(sql)?;
    conn.execute("INSERT INTO task_lists (kind, name, color, position) VALUES ('local', ?1, ?2, ?3)", params![name, color, pos]).map_err(sql)?;
    Ok(Some(conn.last_insert_rowid()))
}

/// Rename (Rave's own lists) or recolour a list, or switch what it opens as
/// (`view`: list | board, checked by the caller). Returns whether it exists.
pub fn update_list(conn: &Connection, id: i64, name: Option<&str>, color: Option<&str>, view: Option<&str>) -> Result<bool, String> {
    let Some(kind) = list_kind(conn, id)? else { return Ok(false) };
    if let Some(n) = name.filter(|_| kind == "local") {
        conn.execute("UPDATE task_lists SET name = ?2 WHERE id = ?1", params![id, n]).map_err(sql)?;
    }
    if let Some(c) = color {
        conn.execute("UPDATE task_lists SET color = ?2 WHERE id = ?1", params![id, c]).map_err(sql)?;
    }
    if let Some(v) = view {
        conn.execute("UPDATE task_lists SET view_mode = ?2 WHERE id = ?1", params![id, v]).map_err(sql)?;
    }
    Ok(true)
}

pub fn list_kind(conn: &Connection, id: i64) -> Result<Option<String>, String> {
    conn.query_row("SELECT kind FROM task_lists WHERE id = ?1", [id], |r| r.get(0)).optional().map_err(sql)
}

/// Delete a list of Rave's own and its tasks.
pub fn delete_local_list(conn: &Connection, id: i64) -> Result<bool, String> {
    let n = conn.execute("DELETE FROM task_lists WHERE id = ?1 AND kind = 'local'", [id]).map_err(sql)?;
    Ok(n > 0)
}

const TASK_SQL: &str = "SELECT t.id, t.list_id, t.uid, t.title, t.notes, t.due, t.due_all_day, t.due_zone, t.priority, t.completed,
        t.completed_at, t.parent_uid, t.reminder_minutes, t.mail_folder, t.mail_uid, t.mail_message_id, t.created_at, t.updated_at,
        l.can_write, t.position, t.assignees, (SELECT r.user_id FROM board_rooms r WHERE r.list_id = t.list_id),
        t.number, t.labels, t.milestone
     FROM tasks t JOIN task_lists l ON l.id = t.list_id";

struct RawRow {
    view: TaskView,
    parent_uid: Option<String>,
}

fn row_to_task(r: &rusqlite::Row<'_>) -> rusqlite::Result<RawRow> {
    let (folder, uid, message_id): (Option<String>, Option<u32>, Option<String>) = (r.get(13)?, r.get(14)?, r.get(15)?);
    let mail = (folder.is_some() || uid.is_some() || message_id.is_some()).then_some(MailView { folder, uid, message_id });
    let assignees = read_assignees(&r.get::<_, String>(20)?);
    let me: Option<String> = r.get(21)?;
    // On a shared board the user is their Matrix ID there; "me" counts
    // only in a list that is not shared.
    let assigned_to_me = match me.as_deref() {
        Some(m) => !m.is_empty() && assignees.iter().any(|a| a == m),
        None => assignees.iter().any(|a| a == ME),
    };
    Ok(RawRow {
        parent_uid: r.get(11)?,
        view: TaskView {
            id: r.get(0)?,
            list_id: r.get(1)?,
            uid: r.get(2)?,
            title: r.get(3)?,
            notes: r.get(4)?,
            due: r.get(5)?,
            due_all_day: r.get::<_, i64>(6)? != 0,
            due_zone: r.get(7)?,
            priority: r.get(8)?,
            completed: r.get::<_, i64>(9)? != 0,
            completed_at: r.get(10)?,
            parent_id: None,
            reminder_minutes: r.get(12)?,
            mail,
            created_at: r.get(16)?,
            updated_at: r.get(17)?,
            can_write: r.get::<_, i64>(18)? != 0,
            position: 0,
            assignees,
            assigned_to_me,
            number: r.get(22)?,
            labels: read_assignees(&r.get::<_, String>(23)?),
            milestone: r.get(24)?,
            links: Vec::new(),
            blocked: false,
            comment_count: 0,
            last_comment_at: None,
            change: None,
        },
    })
}

/// Assign a task in a list that is not shared to the user, or to no one
/// (kept in Rave only). Returns whether the task exists.
pub fn set_mine(conn: &Connection, id: &str, mine: bool) -> Result<bool, String> {
    super::hooks::touch(conn, id, None)?;
    let v = if mine { serde_json::json!([ME]).to_string() } else { "[]".to_string() };
    Ok(conn.execute("UPDATE tasks SET assignees = ?2 WHERE id = ?1", params![id, v]).map_err(sql)? > 0)
}

/// What tasks to list.
#[derive(Debug, Default, Clone)]
pub struct Filter {
    pub list_id: Option<i64>,
    /// open | completed | all
    pub status: Option<String>,
    /// Due on or after / before or on these days (`YYYY-MM-DD`).
    pub due_from: Option<String>,
    pub due_to: Option<String>,
    /// Words in the title or notes (case-insensitive, Unicode); every word
    /// must match. Also `label:`, `milestone:` and `#12` ([`super::marks::Query`]).
    pub q: Option<String>,
    pub limit: Option<i64>,
}

/// Tasks of the shown lists (or one list), due ones first by due date.
pub fn tasks(conn: &Connection, f: &Filter) -> Result<Vec<TaskView>, String> {
    let shown: Vec<i64> = match f.list_id {
        Some(id) => vec![id],
        None => lists(conn)?.into_iter().map(|l| l.id).collect(),
    };
    if shown.is_empty() {
        return Ok(Vec::new());
    }
    let ids = shown.iter().map(i64::to_string).collect::<Vec<_>>().join(",");
    let mut sql_text = format!("{TASK_SQL} WHERE t.list_id IN ({ids})");
    let mut args: Vec<String> = Vec::new();
    match f.status.as_deref() {
        Some("open") => sql_text.push_str(" AND t.completed = 0"),
        Some("completed") => sql_text.push_str(" AND t.completed = 1"),
        _ => {}
    }
    if let Some(from) = &f.due_from {
        args.push(from.clone());
        sql_text.push_str(&format!(" AND t.due IS NOT NULL AND substr(t.due, 1, 10) >= ?{}", args.len()));
    }
    if let Some(to) = &f.due_to {
        args.push(to.clone());
        sql_text.push_str(&format!(" AND t.due IS NOT NULL AND substr(t.due, 1, 10) <= ?{}", args.len()));
    }
    sql_text.push_str(" ORDER BY t.completed, t.due IS NULL, t.due, t.position, t.created_at, t.id");
    let query = super::marks::Query::parse(f.q.as_deref().unwrap_or(""));
    let words = &query.words;
    let limit = f.limit.map(|n| n.clamp(1, 100_000) as usize);
    // SQLite's LIKE and lower() fold ASCII only, so the search filters here (å matches Å).
    if let (Some(n), true) = (limit, words.is_empty() && !query.has_marks()) {
        sql_text.push_str(&format!(" LIMIT {n}"));
    }
    let mut st = conn.prepare(&sql_text).map_err(sql)?;
    let mut rows: Vec<RawRow> = st.query_map(rusqlite::params_from_iter(args.iter()), row_to_task).map_err(sql)?.collect::<Result<_, _>>().map_err(sql)?;
    if query.has_marks() {
        // Labels and milestones by name, as each list's board names them.
        let mut marks: HashMap<i64, super::marks::Marks> = HashMap::new();
        for id in rows.iter().map(|r| r.view.list_id).collect::<std::collections::HashSet<_>>() {
            marks.insert(id, super::marks::of_list(conn, id)?);
        }
        rows.retain(|r| {
            let v = &r.view;
            marks.get(&v.list_id).is_some_and(|m| query.matches(m, &v.labels, v.milestone.as_deref(), v.number))
        });
    }
    if !words.is_empty() || query.has_marks() {
        rows.retain(|r| {
            let text = format!("{}\n{}", r.view.title, r.view.notes).to_lowercase();
            words.iter().all(|w| text.contains(w.as_str()))
        });
        if let Some(n) = limit {
            rows.truncate(n);
        }
    }
    let parents = parent_ids(conn, &rows)?;
    let mut out: Vec<TaskView> = rows
        .into_iter()
        .enumerate()
        .map(|(i, r)| {
            let mut v = r.view;
            v.parent_id = r.parent_uid.and_then(|p| parents.get(&(v.list_id, p)).cloned());
            v.position = i as i64;
            v
        })
        .collect();
    super::links::attach(conn, &mut out)?;
    super::comments::attach(conn, &mut out)?;
    super::seen::attach(conn, &mut out)?;
    Ok(out)
}

/// Rave ids of the parents the rows name (by UID in the same list).
fn parent_ids(conn: &Connection, rows: &[RawRow]) -> Result<HashMap<(i64, String), String>, String> {
    let mut out = HashMap::new();
    let mut st = conn.prepare_cached("SELECT id FROM tasks WHERE list_id = ?1 AND uid = ?2 LIMIT 1").map_err(sql)?;
    for r in rows {
        if let Some(p) = &r.parent_uid {
            let key = (r.view.list_id, p.clone());
            if out.contains_key(&key) {
                continue;
            }
            if let Some(id) = st.query_row(params![r.view.list_id, p], |x| x.get::<_, String>(0)).optional().map_err(sql)? {
                out.insert(key, id);
            }
        }
    }
    Ok(out)
}

pub fn task(conn: &Connection, id: &str) -> Result<Option<TaskView>, String> {
    let Some(row) = conn.query_row(&format!("{TASK_SQL} WHERE t.id = ?1"), [id], row_to_task).optional().map_err(sql)? else {
        return Ok(None);
    };
    let parents = parent_ids(conn, std::slice::from_ref(&row))?;
    let mut v = row.view;
    v.parent_id = row.parent_uid.and_then(|p| parents.get(&(v.list_id, p)).cloned());
    super::links::attach(conn, std::slice::from_mut(&mut v))?;
    super::comments::attach(conn, std::slice::from_mut(&mut v))?;
    super::seen::attach(conn, std::slice::from_mut(&mut v))?;
    Ok(Some(v))
}

// ---------------------------------------------------------------------------
// Storing
// ---------------------------------------------------------------------------

/// A task as a write needs it: where it lives and its stored copy.
#[derive(Debug, Clone)]
pub struct Stored {
    pub id: String,
    pub list_id: i64,
    pub kind: String,
    pub source_id: Option<i64>,
    /// The list's collection URL (caldav) or tasklist id (google).
    pub list_remote: Option<String>,
    pub can_write: bool,
    pub uid: String,
    pub href: Option<String>,
    pub url_path: Option<String>,
    pub etag: Option<String>,
    pub raw: String,
}

pub fn stored(conn: &Connection, id: &str) -> Result<Option<Stored>, String> {
    conn.query_row(
        "SELECT t.id, t.list_id, l.kind, l.source_id, l.remote_id, l.can_write, t.uid, t.href, t.url_path, t.etag, t.raw
         FROM tasks t JOIN task_lists l ON l.id = t.list_id WHERE t.id = ?1",
        [id],
        |r| {
            Ok(Stored {
                id: r.get(0)?,
                list_id: r.get(1)?,
                kind: r.get(2)?,
                source_id: r.get(3)?,
                list_remote: r.get(4)?,
                can_write: r.get::<_, i64>(5)? != 0,
                uid: r.get(6)?,
                href: r.get(7)?,
                url_path: r.get(8)?,
                etag: r.get(9)?,
                raw: r.get(10)?,
            })
        },
    )
    .optional()
    .map_err(sql)
}

/// A list as a write needs it.
#[derive(Debug, Clone)]
pub struct ListTarget {
    pub id: i64,
    pub kind: String,
    pub source_id: Option<i64>,
    pub remote: Option<String>,
    pub can_write: bool,
    pub enabled: bool,
}

pub fn list_target(conn: &Connection, id: i64) -> Result<Option<ListTarget>, String> {
    conn.query_row("SELECT id, kind, source_id, remote_id, can_write, enabled FROM task_lists WHERE id = ?1", [id], |r| {
        Ok(ListTarget {
            id: r.get(0)?,
            kind: r.get(1)?,
            source_id: r.get(2)?,
            remote: r.get(3)?,
            can_write: r.get::<_, i64>(4)? != 0,
            enabled: r.get::<_, i64>(5)? != 0,
        })
    })
    .optional()
    .map_err(sql)
}

/// Where a task is kept on its server.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct RemoteRef {
    pub href: Option<String>,
    pub url_path: Option<String>,
    pub etag: Option<String>,
}

/// Store a task (insert or replace by id) with what was read from it.
/// `position`: Google's sort key (empty elsewhere). The board column is the
/// object's X-RAVE-COLUMN, except in Google lists, where Rave keeps it on its
/// own (Google's copy has none); the card's order and archived flag are
/// Rave's and stay.
pub fn put_task(conn: &Connection, id: &str, list_id: i64, at: &RemoteRef, raw: &str, t: &Todo, position: &str) -> Result<(), String> {
    super::hooks::touch(conn, id, Some(list_id))?;
    let due = t.due.as_ref();
    let mail = t.mail.as_ref();
    conn.execute(
        "INSERT INTO tasks (id, list_id, uid, href, url_path, etag, raw, title, notes, due, due_all_day, due_zone, priority, completed,
             completed_at, status, parent_uid, mail_message_id, mail_folder, mail_uid, reminder_minutes, reminder_at, position, created_at, updated_at,
             column_id)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18, ?19, ?20, ?21, ?22, ?23, ?24, ?25, ?26)
         ON CONFLICT (id) DO UPDATE SET list_id = excluded.list_id, uid = excluded.uid, href = excluded.href, url_path = excluded.url_path,
             etag = excluded.etag, raw = excluded.raw, title = excluded.title, notes = excluded.notes, due = excluded.due,
             due_all_day = excluded.due_all_day, due_zone = excluded.due_zone, priority = excluded.priority, completed = excluded.completed,
             completed_at = excluded.completed_at, status = excluded.status, parent_uid = excluded.parent_uid,
             mail_message_id = excluded.mail_message_id, mail_folder = excluded.mail_folder, mail_uid = excluded.mail_uid,
             reminder_minutes = excluded.reminder_minutes, reminder_at = excluded.reminder_at, position = excluded.position,
             created_at = excluded.created_at, updated_at = excluded.updated_at,
             column_id = CASE WHEN excluded.column_id IS NULL AND (SELECT kind FROM task_lists WHERE id = excluded.list_id) = 'google'
                              THEN tasks.column_id ELSE excluded.column_id END",
        params![
            id,
            list_id,
            t.uid,
            at.href,
            at.url_path,
            at.etag,
            raw,
            t.title,
            t.notes,
            due.map(|d| d.value.clone()),
            due.is_some_and(|d| d.all_day) as i64,
            due.and_then(|d| d.zone.clone()),
            t.priority,
            t.completed as i64,
            t.completed_at,
            t.status,
            t.parent_uid,
            mail.and_then(|m| m.message_id.clone()),
            mail.and_then(|m| m.folder.clone()),
            mail.and_then(|m| m.uid),
            t.reminder_minutes,
            t.reminder_at,
            position,
            t.created_at,
            t.updated_at,
            t.column,
        ],
    )
    .map_err(sql)?;
    super::marks::after_put(conn, id, list_id, &t.categories)?;
    super::links::after_put(conn, id, list_id, t)
}

/// The Rave id and stored mail link of a synced task (by its href).
fn by_href(conn: &Connection, list_id: i64, href: &str) -> Result<Option<(String, Option<vtodo::MailLink>)>, String> {
    conn.query_row(
        "SELECT id, mail_message_id, mail_folder, mail_uid FROM tasks WHERE list_id = ?1 AND href = ?2",
        params![list_id, href],
        |r| {
            let (m, f, u): (Option<String>, Option<String>, Option<u32>) = (r.get(1)?, r.get(2)?, r.get(3)?);
            Ok((r.get(0)?, (m.is_some() || f.is_some() || u.is_some()).then_some(vtodo::MailLink { message_id: m, folder: f, uid: u })))
        },
    )
    .optional()
    .map_err(sql)
}

/// A task fetched from a server, stored under its href (keeping its Rave
/// id). The server's copy wins, except that a link to the mail the task was
/// made from is never lost to a copy without one: another client that drops
/// unknown properties does not take it away in Rave.
pub fn put_remote(conn: &Connection, list_id: i64, at: &RemoteRef, raw: &str, t: &Todo, position: &str) -> Result<String, String> {
    let href = at.href.as_deref().ok_or("no href")?;
    let (id, kept_mail) = match by_href(conn, list_id, href)? {
        Some((id, mail)) => (id, mail),
        None => (uuid::Uuid::new_v4().to_string(), None),
    };
    let mut t = t.clone();
    if t.mail.is_none() {
        t.mail = kept_mail;
    }
    put_task(conn, &id, list_id, at, raw, &t, position)?;
    Ok(id)
}

pub fn remove_by_href(conn: &Connection, list_id: i64, href: &str) -> Result<(), String> {
    super::hooks::touch_href(conn, list_id, href)?;
    conn.execute("DELETE FROM tasks WHERE list_id = ?1 AND href = ?2", params![list_id, href]).map_err(sql)?;
    Ok(())
}

pub fn remove_task(conn: &Connection, id: &str) -> Result<bool, String> {
    super::hooks::touch(conn, id, None)?;
    Ok(conn.execute("DELETE FROM tasks WHERE id = ?1", [id]).map_err(sql)? > 0)
}

/// Hrefs and etags of a synced list.
pub fn etags(conn: &Connection, list_id: i64) -> Result<HashMap<String, Option<String>>, String> {
    let mut st = conn.prepare("SELECT href, etag FROM tasks WHERE list_id = ?1 AND href IS NOT NULL").map_err(sql)?;
    st.query_map([list_id], |r| Ok((r.get::<_, String>(0)?, r.get::<_, Option<String>>(1)?))).map_err(sql)?.collect::<Result<_, _>>().map_err(sql)
}

/// The limits, checked after a sync's changes (in its transaction): over
/// them, the transaction is dropped and the old copy stays.
pub fn check_limits(conn: &Connection, list_id: i64, kind: &str, source: Option<i64>) -> Result<(), String> {
    let n: i64 = conn.query_row("SELECT COUNT(*) FROM tasks WHERE list_id = ?1", [list_id], |r| r.get(0)).map_err(sql)?;
    if n > MAX_TASKS_PER_LIST {
        return Err(crate::calendar::http::codes::TOO_MANY_EVENTS.to_string());
    }
    if let Some(s) = source {
        let bytes: i64 = conn
            .query_row(
                "SELECT COALESCE(SUM(length(t.raw)), 0) FROM tasks t JOIN task_lists l ON l.id = t.list_id WHERE l.kind = ?1 AND l.source_id = ?2",
                params![kind, s],
                |r| r.get(0),
            )
            .map_err(sql)?;
        if bytes > MAX_SOURCE_BYTES {
            return Err(crate::calendar::http::codes::TOO_LARGE.to_string());
        }
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// Synced lists and detaching
// ---------------------------------------------------------------------------

/// A synced list as a sync needs it.
#[derive(Debug, Clone)]
pub struct SyncedList {
    pub id: i64,
    pub remote: String,
    pub enabled: bool,
    pub ctag: Option<String>,
}

pub fn synced_lists(conn: &Connection, kind: &str, source: i64) -> Result<Vec<SyncedList>, String> {
    let mut st = conn
        .prepare("SELECT id, remote_id, enabled, ctag FROM task_lists WHERE kind = ?1 AND source_id = ?2 ORDER BY position, id")
        .map_err(sql)?;
    st.query_map(params![kind, source], |r| {
        Ok(SyncedList { id: r.get(0)?, remote: r.get(1)?, enabled: r.get::<_, i64>(2)? != 0, ctag: r.get(3)? })
    })
    .map_err(sql)?
    .collect::<Result<_, _>>()
    .map_err(sql)
}

/// A list on the server as a listing found it.
#[derive(Debug, Clone, PartialEq)]
pub struct Listed {
    /// URL (caldav) or tasklist id (google).
    pub remote: String,
    /// Compared form of `remote` (decoded URL path, or the id).
    pub key: String,
    pub name: String,
    pub color: Option<String>,
    pub can_write: bool,
}

const ROTATION: [&str; 8] = ["blue", "green", "purple", "orange", "teal", "pink", "red", "yellow"];

/// What following a listing did with the lists the server no longer has.
#[derive(Debug, Default, PartialEq)]
pub struct ListingApplied {
    /// Lists of Rave's own their tasks went to.
    pub detached: Vec<i64>,
    /// Lists kept on the account, switched off with their tasks: no room
    /// for another list of Rave's own ([`Detach::Full`]).
    pub kept_off: usize,
}

/// Follow a listing of an account's lists: new ones added (on), names and
/// write access updated. Lists the server no longer has are detached (kept
/// as lists of Rave's own with their tasks), never dropped; when there is no
/// room for that, kept on the account switched off. A listing of
/// [`MAX_LISTED`] lists may have been cut short: it detaches nothing.
pub fn apply_listing(conn: &Connection, kind: &str, source: i64, account: &str, listed: &[Listed], key_of: fn(&str) -> String) -> Result<ListingApplied, String> {
    let stored = synced_lists(conn, kind, source)?;
    let complete = listed.len() < MAX_LISTED;
    let by_key: HashMap<String, &Listed> = listed.iter().map(|l| (l.key.clone(), l)).collect();
    let mut have = std::collections::HashSet::new();
    let mut out = ListingApplied::default();
    for row in &stored {
        let key = key_of(&row.remote);
        match by_key.get(&key) {
            Some(l) => {
                have.insert(key);
                conn.execute("UPDATE task_lists SET name = ?2, can_write = ?3 WHERE id = ?1", params![row.id, l.name, l.can_write as i64]).map_err(sql)?;
            }
            None if !complete => {}
            None => match detach_list(conn, row.id, account)? {
                Detach::Full => {
                    keep_off(conn, row.id)?;
                    out.kept_off += 1;
                }
                d => {
                    if let Detach::Into(id) = d {
                        out.detached.push(id);
                    }
                    conn.execute("DELETE FROM task_lists WHERE id = ?1", [row.id]).map_err(sql)?;
                }
            },
        }
    }
    let n = stored.len();
    for (i, l) in listed.iter().filter(|l| !have.contains(&l.key)).enumerate() {
        let color = l.color.as_deref().map(crate::calendar::store::nearest_color).unwrap_or(ROTATION[(n + i) % ROTATION.len()]);
        conn.execute(
            "INSERT OR IGNORE INTO task_lists (kind, source_id, remote_id, name, color, can_write, position) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            params![kind, source, l.remote, l.name, color, l.can_write as i64, (n + i) as i64],
        )
        .map_err(sql)?;
    }
    Ok(out)
}

/// A synced list that cannot be detached: switched off on the account's
/// card, its tasks kept with it (not shown, no reminders) until there is room.
fn keep_off(conn: &Connection, list_id: i64) -> Result<(), String> {
    conn.execute("UPDATE task_lists SET enabled = 0, sync_token = NULL, ctag = NULL WHERE id = ?1", [list_id]).map_err(sql)?;
    Ok(())
}

/// What detaching a list did.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Detach {
    /// The list had no tasks: nothing kept.
    Empty,
    /// The tasks went to this list of Rave's own (new, or the one an earlier
    /// detach of the same list made).
    Into(i64),
    /// No room: [`MAX_LOCAL_LISTS`] lists of Rave's own, or the detached
    /// tasks would pass [`MAX_DETACHED_BYTES`]. Nothing moved.
    Full,
}

/// Keep a synced list's tasks as a list of Rave's own, "<list> (from
/// <account>)": the tasks move there with their iCalendar objects (so they
/// can be edited and moved on), forgetting where they were on the server.
/// Nothing changes on the server. A detached list of that name already there
/// (the same list switched off and on again) takes them: a task it has
/// already (same UID) stays as it is there. Past the limits, nothing moves
/// ([`Detach::Full`]); `capped` false (the user removing an account or its
/// tasks, once) skips the list count, not the byte limit.
pub fn detach_list(conn: &Connection, list_id: i64, account: &str) -> Result<Detach, String> {
    detach_list_with(conn, list_id, account, true)
}

fn detach_list_with(conn: &Connection, list_id: i64, account: &str, capped: bool) -> Result<Detach, String> {
    let (n, bytes): (i64, i64) = conn
        .query_row("SELECT COUNT(*), COALESCE(SUM(length(raw)), 0) FROM tasks WHERE list_id = ?1", [list_id], |r| Ok((r.get(0)?, r.get(1)?)))
        .map_err(sql)?;
    if n == 0 {
        return Ok(Detach::Empty);
    }
    let (name, color): (String, String) = conn.query_row("SELECT name, color FROM task_lists WHERE id = ?1", [list_id], |r| Ok((r.get(0)?, r.get(1)?))).map_err(sql)?;
    let account = account.trim();
    let new_name = if account.is_empty() { name } else { format!("{name} (from {account})") };
    let new_name = crate::calendar::ics::clip_chars(&new_name, MAX_LIST_NAME_CHARS);
    let held: i64 = conn
        .query_row("SELECT COALESCE(SUM(length(t.raw)), 0) FROM tasks t JOIN task_lists l ON l.id = t.list_id WHERE l.kind = 'local' AND l.detached = 1", [], |r| r.get(0))
        .map_err(sql)?;
    if held + bytes > MAX_DETACHED_BYTES {
        return Ok(Detach::Full);
    }
    let earlier: Option<i64> = conn
        .query_row("SELECT id FROM task_lists WHERE kind = 'local' AND detached = 1 AND name = ?1 ORDER BY id LIMIT 1", [&new_name], |r| r.get(0))
        .optional()
        .map_err(sql)?;
    if let Some(into) = earlier {
        let there: i64 = conn.query_row("SELECT COUNT(*) FROM tasks WHERE list_id = ?1", [into], |r| r.get(0)).map_err(sql)?;
        if there + n > MAX_TASKS_PER_LIST {
            return Ok(Detach::Full);
        }
        // A task the list has already stays as it is there, with the
        // comments of the one not kept (Rave's own, gone with it else).
        conn.execute(
            "UPDATE task_comments SET task_id = (SELECT kept.id FROM tasks kept JOIN tasks gone ON gone.uid = kept.uid WHERE kept.list_id = ?2 AND gone.id = task_comments.task_id)
             WHERE task_id IN (SELECT id FROM tasks WHERE list_id = ?1 AND uid IN (SELECT uid FROM tasks WHERE list_id = ?2))",
            params![list_id, into],
        )
        .map_err(sql)?;
        conn.execute("DELETE FROM tasks WHERE list_id = ?1 AND uid IN (SELECT uid FROM tasks WHERE list_id = ?2)", params![list_id, into]).map_err(sql)?;
        // Numbers the list has given already: those tasks get new ones.
        conn.execute("UPDATE tasks SET number = NULL WHERE list_id = ?1 AND number IN (SELECT number FROM tasks WHERE list_id = ?2 AND number IS NOT NULL)", params![list_id, into])
            .map_err(sql)?;
        conn.execute("UPDATE tasks SET list_id = ?2, href = NULL, url_path = NULL, etag = NULL WHERE list_id = ?1", params![list_id, into]).map_err(sql)?;
        super::marks::fill_numbers(conn, into)?;
        return Ok(Detach::Into(into));
    }
    let lists: i64 = conn.query_row("SELECT COUNT(*) FROM task_lists WHERE kind = 'local'", [], |r| r.get(0)).map_err(sql)?;
    if capped && lists >= MAX_LOCAL_LISTS {
        return Ok(Detach::Full);
    }
    let pos: i64 = conn.query_row("SELECT COALESCE(MAX(position), 0) + 1 FROM task_lists WHERE kind = 'local'", [], |r| r.get(0)).map_err(sql)?;
    conn.execute(
        "INSERT INTO task_lists (kind, name, color, detached, position) VALUES ('local', ?1, ?2, 1, ?3)",
        params![new_name, color, pos],
    )
    .map_err(sql)?;
    let new_id = conn.last_insert_rowid();
    conn.execute("UPDATE tasks SET list_id = ?2, href = NULL, url_path = NULL, etag = NULL WHERE list_id = ?1", params![list_id, new_id]).map_err(sql)?;
    Ok(Detach::Into(new_id))
}

/// A list switched off: its tasks kept as a list of Rave's own (`keep`) or
/// forgotten in Rave; the list stays on the account's card, off, and starts
/// over when switched on again. With no room for another list of Rave's own,
/// `keep` leaves the tasks with the switched-off list (on again, they show
/// again). Returns whether the list exists.
pub fn switch_off_list(conn: &Connection, kind: &str, source: i64, list_id: i64, keep: bool, account: &str) -> Result<bool, String> {
    let tx = write_tx(conn)?;
    let found = tx
        .execute("UPDATE task_lists SET enabled = 0, sync_token = NULL, ctag = NULL WHERE id = ?1 AND kind = ?2 AND source_id = ?3", params![list_id, kind, source])
        .map_err(sql)?
        > 0;
    if found {
        let kept = keep && detach_list(&tx, list_id, account)? == Detach::Full;
        if !kept {
            tx.execute("DELETE FROM tasks WHERE list_id = ?1", [list_id]).map_err(sql)?;
        }
    }
    tx.commit().map_err(sql)?;
    Ok(found)
}

/// A list switched on: synced from the next sync.
pub fn switch_on_list(conn: &Connection, kind: &str, source: i64, list_id: i64) -> Result<bool, String> {
    Ok(conn.execute("UPDATE task_lists SET enabled = 1 WHERE id = ?1 AND kind = ?2 AND source_id = ?3", params![list_id, kind, source]).map_err(sql)? > 0)
}

/// Every list of an account goes (its Tasks switched off, or the account
/// removed): tasks kept as lists of Rave's own (`keep`) or forgotten in
/// Rave. Nothing changes on the server. Call inside the caller's transaction.
/// The user's own choice, once per account: not held to [`MAX_LOCAL_LISTS`]
/// (a listing has at most [`MAX_LISTED`], and the same lists again join the
/// copies made before); past [`MAX_DETACHED_BYTES`] tasks are not kept.
pub fn release_source(conn: &Connection, kind: &str, source: i64, keep: bool, account: &str) -> Result<(), String> {
    for l in synced_lists(conn, kind, source)? {
        if keep && detach_list_with(conn, l.id, account, false)? == Detach::Full {
            tracing::warn!(list = l.id, "tasks: no room to keep a released list's tasks");
        }
        conn.execute("DELETE FROM tasks WHERE list_id = ?1", [l.id]).map_err(sql)?;
        conn.execute("DELETE FROM task_lists WHERE id = ?1", [l.id]).map_err(sql)?;
    }
    Ok(())
}

/// The server says one list is gone for good (404/410): kept as a list of
/// Rave's own, or with no room for that, switched off with its tasks.
pub fn list_gone(conn: &Connection, list_id: i64, account: &str) -> Result<(), String> {
    list_gone_kept(conn, list_id, account).map(|_| ())
}

/// [`list_gone`]; returns whether the list stayed on the account, switched off.
pub fn list_gone_kept(conn: &Connection, list_id: i64, account: &str) -> Result<bool, String> {
    let tx = write_tx(conn)?;
    let full = detach_list(&tx, list_id, account)? == Detach::Full;
    if full {
        keep_off(&tx, list_id)?;
    } else {
        tx.execute("DELETE FROM task_lists WHERE id = ?1", [list_id]).map_err(sql)?;
    }
    tx.commit().map_err(sql)?;
    Ok(full)
}

pub fn set_sync_state(conn: &Connection, list_id: i64, token: Option<&str>, ctag: Option<&str>) -> Result<(), String> {
    conn.execute("UPDATE task_lists SET sync_token = ?2, ctag = ?3 WHERE id = ?1", params![list_id, token, ctag]).map_err(sql)?;
    Ok(())
}

/// Per-list view on an account's card.
#[derive(Debug, Clone, Default, Serialize, PartialEq)]
pub struct CardList {
    pub id: i64,
    pub name: String,
    pub can_write: bool,
    pub tasks: i64,
    pub enabled: bool,
}

pub fn card_lists(conn: &Connection, kind: &str, source: i64) -> Result<Vec<CardList>, String> {
    let mut st = conn
        .prepare(
            "SELECT l.id, l.name, l.can_write, (SELECT COUNT(*) FROM tasks t WHERE t.list_id = l.id), l.enabled
             FROM task_lists l WHERE l.kind = ?1 AND l.source_id = ?2 ORDER BY l.name COLLATE NOCASE, l.id",
        )
        .map_err(sql)?;
    st.query_map(params![kind, source], |r| {
        Ok(CardList { id: r.get(0)?, name: r.get(1)?, can_write: r.get::<_, i64>(2)? != 0, tasks: r.get(3)?, enabled: r.get::<_, i64>(4)? != 0 })
    })
    .map_err(sql)?
    .collect::<Result<_, _>>()
    .map_err(sql)
}

// ---------------------------------------------------------------------------
// Reminders
// ---------------------------------------------------------------------------

/// Reminders of open tasks firing in `(from, to]` (unix seconds), as the
/// calendar's reminders are pushed. Ids are `task:<list>:<task>`.
pub fn due_reminders(conn: &Connection, from: i64, to: i64) -> Result<Vec<DueReminder>, String> {
    let zone = vtodo::zone_or_utc(crate::db::calendar::saved_time_zone(conn).as_deref());
    let mut st = conn
        .prepare(
            "SELECT t.id, t.list_id, t.title, t.due, t.due_all_day, t.due_zone, t.reminder_at, t.reminder_minutes
             FROM tasks t JOIN task_lists l ON l.id = t.list_id
             WHERE t.completed = 0 AND t.reminder_at > ?1 AND t.reminder_at <= ?2 AND l.enabled = 1",
        )
        .map_err(sql)?;
    let rows = st
        .query_map(params![from, to], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, i64>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, Option<String>>(3)?,
                r.get::<_, i64>(4)? != 0,
                r.get::<_, Option<String>>(5)?,
                r.get::<_, i64>(6)?,
                r.get::<_, Option<i64>>(7)?,
            ))
        })
        .map_err(sql)?
        .collect::<Result<Vec<_>, _>>()
        .map_err(sql)?;
    Ok(rows
        .into_iter()
        .map(|(id, list, title, due, all_day, due_zone, at, minutes)| {
            let due_at = due
                .map(|value| vtodo::Due { value, all_day, zone: due_zone })
                .and_then(|d| vtodo::due_instant(&d, zone))
                .map(|d| d.timestamp())
                .unwrap_or(at);
            let start = chrono::DateTime::from_timestamp(due_at, 0).unwrap_or_default().format("%Y-%m-%dT%H:%M:%SZ").to_string();
            DueReminder {
                id: format!("task:{list}:{id}"),
                ical_uid: None,
                title: if title.trim().is_empty() { "(No title)".to_string() } else { title },
                start,
                location: String::new(),
                meeting_url: None,
                minutes_before: minutes.unwrap_or((due_at - at) / 60).max(0),
            }
        })
        .collect())
}
