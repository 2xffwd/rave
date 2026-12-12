//! A task list shown as a Kanban board (docs/tasks.md; design:
//! docs/design/task-boards.md, phase 1).
//!
//! - **Layout** (`task_lists.board`): the columns, in the shape a shared
//!   board's `se.sensnology.rave.board` state event will have, so sharing a
//!   board later sends this JSON as it is. Unknown keys are kept on every
//!   change. No layout saved: [`Board::default`] (To do, In progress, Done).
//! - **Which column a card is in** follows the task's STATUS through the
//!   column's role (`todo` NEEDS-ACTION, `in_progress` IN-PROCESS, `done`
//!   COMPLETED, `cancelled` CANCELLED). A column without a role holds open
//!   tasks named by `X-RAVE-COLUMN` in the VTODO; Google lists hold only done
//!   or not, so Rave keeps their column itself (`tasks.column_id`). A status
//!   changed elsewhere wins: the card moves to that status's column.
//! - **Order in a column**: `tasks.order_key`, a fractional index
//!   ([`super::order`]); cards without one follow, in the list's own order.
//! - **Moving a card** writes the new status (and X-RAVE-COLUMN) through the
//!   normal task write of its list kind ([`super::update_with`]: only those
//!   properties change, a server copy changed meanwhile is merged), then the
//!   order key, which is Rave's only.

use std::collections::HashMap;

use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use super::order;
use super::store::{self, sql, write_tx, TaskView};
use super::vtodo::{is_column_id, Patch};
use super::{Backends, TaskError};
use crate::db;

/// The layout format written (`format` in the layout).
pub const FORMAT: u32 = 1;
pub const MAX_COLUMNS: usize = 30;
pub const MAX_COLUMN_NAME_CHARS: usize = 100;
/// A layout as stored (as a shared board's state event it must stay small).
pub const MAX_LAYOUT_BYTES: usize = 16 * 1024;

/// What a column stands for in VTODO terms.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Role {
    Todo,
    InProgress,
    Done,
    Cancelled,
}

impl Role {
    pub fn parse(s: &str) -> Option<Role> {
        match s {
            "todo" => Some(Role::Todo),
            "in_progress" => Some(Role::InProgress),
            "done" => Some(Role::Done),
            "cancelled" => Some(Role::Cancelled),
            _ => None,
        }
    }
}

/// A task's status as its list holds it (a Google list: done or not).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Held {
    NeedsAction,
    InProcess,
    Completed,
    Cancelled,
}

impl Held {
    /// From the task's STATUS and done flag.
    pub fn of(status: Option<&str>, completed: bool, google: bool) -> Held {
        if google {
            return if completed { Held::Completed } else { Held::NeedsAction };
        }
        match status {
            Some("COMPLETED") => Held::Completed,
            Some("CANCELLED") => Held::Cancelled,
            Some("IN-PROCESS") => Held::InProcess,
            _ if completed => Held::Completed,
            _ => Held::NeedsAction,
        }
    }

    pub fn status(self) -> &'static str {
        match self {
            Held::NeedsAction => "NEEDS-ACTION",
            Held::InProcess => "IN-PROCESS",
            Held::Completed => "COMPLETED",
            Held::Cancelled => "CANCELLED",
        }
    }
}

/// A column. An empty `name` on a column with a role: named after the role
/// in the user's language (the default columns are so).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Column {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub role: Option<String>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

impl Column {
    fn new(id: &str, role: &str) -> Column {
        Column { id: id.to_string(), name: String::new(), role: Some(role.to_string()), extra: Map::new() }
    }

    pub fn role(&self) -> Option<Role> {
        self.role.as_deref().and_then(Role::parse)
    }

    /// The status a card in this column has.
    pub fn held(&self, google: bool) -> Held {
        match self.role() {
            Some(Role::Done) => Held::Completed,
            Some(Role::Cancelled) if google => Held::Completed,
            Some(Role::Cancelled) => Held::Cancelled,
            Some(Role::InProgress) if !google => Held::InProcess,
            _ => Held::NeedsAction,
        }
    }

    fn open(&self) -> bool {
        !matches!(self.role(), Some(Role::Done | Role::Cancelled))
    }
}

/// A board's layout.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Board {
    #[serde(default = "format_one")]
    pub format: u32,
    #[serde(default)]
    pub columns: Vec<Column>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

fn format_one() -> u32 {
    FORMAT
}

impl Default for Board {
    fn default() -> Self {
        Board { format: FORMAT, columns: vec![Column::new("todo", "todo"), Column::new("doing", "in_progress"), Column::new("done", "done")], extra: Map::new() }
    }
}

/// Why a layout was refused (the field).
pub type LayoutError = &'static str;

impl Board {
    /// A stored layout, made safe to use: columns with a bad or repeated id
    /// dropped, a role taken by an earlier column cleared. Unreadable or
    /// without columns: the default.
    pub fn read(stored: Option<&str>) -> Board {
        let Some(mut b) = stored.and_then(|s| serde_json::from_str::<Board>(s).ok()) else { return Board::default() };
        let mut ids = std::collections::HashSet::new();
        b.columns.retain(|c| is_column_id(&c.id) && ids.insert(c.id.clone()));
        b.columns.truncate(MAX_COLUMNS);
        let mut roles = Vec::new();
        for c in &mut b.columns {
            match c.role() {
                Some(r) if roles.contains(&r) => c.role = None,
                Some(r) => roles.push(r),
                None => c.role = None,
            }
        }
        if b.columns.is_empty() { Board::default() } else { b }
    }

    /// A layout as the user sends it, checked.
    pub fn check(&self) -> Result<(), LayoutError> {
        if self.columns.is_empty() || self.columns.len() > MAX_COLUMNS {
            return Err("columns");
        }
        let mut ids = std::collections::HashSet::new();
        let mut roles = Vec::new();
        for c in &self.columns {
            if !is_column_id(&c.id) || !ids.insert(c.id.as_str()) {
                return Err("column_id");
            }
            if let Some(r) = &c.role {
                let r = Role::parse(r).ok_or("role")?;
                if roles.contains(&r) {
                    return Err("role");
                }
                roles.push(r);
            }
            if c.name.chars().count() > MAX_COLUMN_NAME_CHARS || c.name.chars().any(char::is_control) || (c.name.trim().is_empty() && c.role.is_none()) {
                return Err("name");
            }
        }
        if serde_json::to_string(self).ok().is_none_or(|s| s.len() > MAX_LAYOUT_BYTES) {
            return Err("columns");
        }
        Ok(())
    }

    /// The column a card is in: the one it names when that column holds its
    /// status, else the column of its status's role. `None`: a done card on
    /// a board without a done (or cancelled) column, not shown.
    pub fn column_for(&self, held: Held, named: Option<&str>, google: bool) -> Option<usize> {
        if let Some(n) = named
            && let Some(i) = self.columns.iter().position(|c| c.id == n)
            && self.columns[i].held(google) == held
        {
            return Some(i);
        }
        let by_role = |r: Role| self.columns.iter().position(|c| c.role() == Some(r));
        let first_open = || self.columns.iter().position(Column::open);
        match held {
            Held::Completed => by_role(Role::Done).or_else(|| by_role(Role::Cancelled)),
            Held::Cancelled => by_role(Role::Cancelled).or_else(|| by_role(Role::Done)),
            Held::InProcess => by_role(Role::InProgress).or_else(|| by_role(Role::Todo)).or_else(first_open),
            Held::NeedsAction => by_role(Role::Todo).or_else(first_open),
        }
    }

    /// What a card moved into column `to` changes in the task: its status
    /// (only when it is not that already, so a done time stays), and for
    /// VTODO lists its X-RAVE-COLUMN. Google lists keep the column in Rave.
    pub fn move_patch(&self, to: usize, held: Held, named: Option<&str>, google: bool) -> Patch {
        let col = &self.columns[to];
        let want = col.held(google);
        let mut p = Patch::default();
        if google {
            if want != held {
                p.completed = Some(want == Held::Completed);
            }
            return p;
        }
        if want != held {
            p.status = Some(want.status().to_string());
        }
        let want_named = col.role().is_none().then(|| col.id.clone());
        if want_named.as_deref() != named {
            p.column = Some(want_named);
        }
        p
    }
}

/// A card as arranging needs it.
#[derive(Debug, Clone, PartialEq)]
pub struct Fact {
    pub id: String,
    pub held: Held,
    /// X-RAVE-COLUMN, or Google's column kept in Rave.
    pub named: Option<String>,
    pub key: String,
    pub archived: bool,
}

/// The cards of each column in board order (indexes into `facts`, which is
/// in the list's own order). Keyed cards first by key (then id, as a shared
/// board breaks ties), then the others as the list orders them.
pub fn arrange(board: &Board, facts: &[Fact], google: bool) -> Vec<Vec<usize>> {
    let mut cols = vec![Vec::new(); board.columns.len()];
    for (i, f) in facts.iter().enumerate() {
        if let Some(c) = board.column_for(f.held, f.named.as_deref(), google) {
            cols[c].push(i);
        }
    }
    for col in &mut cols {
        col.sort_by(|&a, &b| {
            let (fa, fb) = (&facts[a], &facts[b]);
            match (order::sorts(&fa.key), order::sorts(&fb.key)) {
                (true, true) => fa.key.as_bytes().cmp(fb.key.as_bytes()).then_with(|| fa.id.cmp(&fb.id)),
                (true, false) => std::cmp::Ordering::Less,
                (false, true) => std::cmp::Ordering::Greater,
                (false, false) => a.cmp(&b),
            }
        });
    }
    cols
}

// ---------------------------------------------------------------------------
// The database
// ---------------------------------------------------------------------------

/// A list as its board needs it.
struct ListRow {
    kind: String,
    can_write: bool,
    view: String,
    board: Option<String>,
}

fn list_row(conn: &Connection, list_id: i64) -> Result<Option<ListRow>, String> {
    conn.query_row("SELECT kind, can_write, view_mode, board FROM task_lists WHERE id = ?1", [list_id], |r| {
        Ok(ListRow { kind: r.get(0)?, can_write: r.get::<_, i64>(1)? != 0, view: r.get(2)?, board: r.get(3)? })
    })
    .optional()
    .map_err(sql)
}

/// The list's cards in its own order: open first by due date, then done
/// ones, latest first.
pub fn facts(conn: &Connection, list_id: i64, google: bool) -> Result<Vec<Fact>, String> {
    let mut st = conn
        .prepare(
            "SELECT id, status, completed, column_id, order_key, archived FROM tasks WHERE list_id = ?1
             ORDER BY completed, CASE WHEN completed = 1 THEN completed_at END DESC, due IS NULL, due, position, created_at, id",
        )
        .map_err(sql)?;
    st.query_map([list_id], |r| {
        let status: Option<String> = r.get(1)?;
        Ok(Fact {
            id: r.get(0)?,
            held: Held::of(status.as_deref(), r.get::<_, i64>(2)? != 0, google),
            named: r.get(3)?,
            key: r.get(4)?,
            archived: r.get::<_, i64>(5)? != 0,
        })
    })
    .map_err(sql)?
    .collect::<Result<_, _>>()
    .map_err(sql)
}

/// A card as the API shows it: the task and its place.
#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct Card {
    #[serde(flatten)]
    pub task: TaskView,
    pub column: String,
    pub order_key: String,
    pub archived: bool,
    /// A shared board's card with a change the homeserver has not
    /// confirmed yet.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub pending: bool,
}

/// A list's board.
#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct BoardView {
    pub list_id: i64,
    pub kind: String,
    pub can_write: bool,
    /// What the list opens as: list | board.
    pub view: String,
    pub format: u32,
    pub columns: Vec<Column>,
    /// No layout saved yet: the default columns.
    pub default: bool,
    /// Column by column, each in board order; archived cards included.
    pub cards: Vec<Card>,
    /// A shared board (kind `matrix`): the room, the user's role.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub shared: Option<super::shared::SharedView>,
    /// The board's labels and milestones (`super::marks`).
    #[serde(flatten)]
    pub marks: super::marks::Marks,
}

/// A list's board; `None`: no such list.
pub fn load(conn: &Connection, list_id: i64) -> Result<Option<BoardView>, String> {
    let Some(l) = list_row(conn, list_id)? else { return Ok(None) };
    let google = l.kind == "google";
    let board = Board::read(l.board.as_deref());
    let facts = facts(conn, list_id, google)?;
    let mut views: HashMap<String, TaskView> =
        store::tasks(conn, &store::Filter { list_id: Some(list_id), status: Some("all".into()), ..Default::default() })?.into_iter().map(|t| (t.id.clone(), t)).collect();
    let shared = if l.kind == "matrix" { super::shared::shared_view(conn, list_id)? } else { None };
    let pending = if shared.is_some() { super::shared::pending_tasks(conn, list_id)? } else { Default::default() };
    let mut cards = Vec::with_capacity(facts.len());
    for (c, col) in arrange(&board, &facts, google).into_iter().enumerate() {
        for i in col {
            let f = &facts[i];
            if let Some(task) = views.remove(&f.id) {
                let pending = pending.contains(&f.id);
                cards.push(Card { task, column: board.columns[c].id.clone(), order_key: f.key.clone(), archived: f.archived, pending });
            }
        }
    }
    Ok(Some(BoardView {
        list_id,
        kind: l.kind,
        can_write: l.can_write,
        view: l.view,
        format: board.format,
        default: l.board.is_none(),
        marks: super::marks::Marks::of(&board).public(),
        columns: board.columns,
        cards,
        shared,
    }))
}

/// A column as the user sends it: no id for a new one.
#[derive(Debug, Clone, Deserialize)]
pub struct ColumnInput {
    #[serde(default)]
    pub id: Option<String>,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub role: Option<String>,
}

/// A new column's id: short, random, never one the board has.
fn new_column_id(taken: &[Column]) -> String {
    loop {
        let id = format!("c{}", &uuid::Uuid::new_v4().simple().to_string()[..8]);
        if !taken.iter().any(|c| c.id == id) {
            return id;
        }
    }
}

/// The layout with the columns the user set (order, names, roles; new
/// ones get an id), keeping whatever else the stored layout and its columns
/// hold. A removed column's cards go to their status's column; nothing in
/// the tasks changes.
pub fn with_columns(stored: Option<&str>, input: &[ColumnInput]) -> Result<Board, LayoutError> {
    let old = Board::read(stored);
    let mut board = Board { columns: Vec::with_capacity(input.len()), ..old.clone() };
    board.format = FORMAT;
    for c in input {
        let kept = c.id.as_deref().and_then(|id| old.columns.iter().find(|o| o.id == id));
        let id = match &c.id {
            Some(id) => id.clone(),
            None => new_column_id(&old.columns.iter().chain(&board.columns).cloned().collect::<Vec<_>>()),
        };
        board.columns.push(Column {
            id,
            name: c.name.trim().to_string(),
            role: c.role.clone().filter(|r| !r.is_empty()),
            extra: kept.map(|k| k.extra.clone()).unwrap_or_default(),
        });
    }
    board.check()?;
    Ok(board)
}

/// Save a list's layout. Returns whether the list exists.
pub fn save_layout(conn: &Connection, list_id: i64, board: &Board) -> Result<bool, String> {
    let json = serde_json::to_string(board).map_err(|e| e.to_string())?;
    Ok(conn.execute("UPDATE task_lists SET board = ?2 WHERE id = ?1", params![list_id, json]).map_err(sql)? > 0)
}

/// The stored layout of a list (`Ok(None)`: no such list; `Some(None)`: none saved).
pub fn stored_layout(conn: &Connection, list_id: i64) -> Result<Option<Option<String>>, String> {
    conn.query_row("SELECT board FROM task_lists WHERE id = ?1", [list_id], |r| r.get(0)).optional().map_err(sql)
}

/// Where a moved card goes in its new column.
#[derive(Debug, Clone, Default, Deserialize)]
pub struct Spot {
    /// The card it goes right after (in the column shown), else
    pub after: Option<String>,
    /// the card it goes right before; neither (or not there): the bottom.
    pub before: Option<String>,
}

/// Give the card `task_id` its order key in column `to` (its status is
/// already that column's). In one transaction; Google's column is set here.
pub fn place(conn: &Connection, list_id: i64, task_id: &str, to: &str, spot: &Spot) -> Result<(), String> {
    let tx = write_tx(conn)?;
    super::hooks::touch(&tx, task_id, Some(list_id))?;
    let l = list_row(&tx, list_id)?.ok_or("no such list")?;
    let google = l.kind == "google";
    let board = Board::read(l.board.as_deref());
    let to_idx = board.columns.iter().position(|c| c.id == to).ok_or("no such column")?;
    if google {
        tx.execute("UPDATE tasks SET column_id = ?2 WHERE id = ?1", params![task_id, to]).map_err(sql)?;
    }
    let facts = facts(&tx, list_id, google)?;
    let cols = arrange(&board, &facts, google);
    let column: Vec<(String, String)> = cols[to_idx].iter().map(|&i| &facts[i]).filter(|f| f.id != task_id).map(|f| (f.id.clone(), f.key.clone())).collect();
    let pos = |id: &Option<String>| id.as_ref().and_then(|id| column.iter().position(|(c, _)| c == id));
    let index = match (pos(&spot.after), pos(&spot.before)) {
        (Some(a), _) => a + 1,
        (None, Some(b)) => b,
        (None, None) => column.len(),
    };
    {
        let mut st = tx.prepare_cached("UPDATE tasks SET order_key = ?2 WHERE id = ?1").map_err(sql)?;
        for (id, key) in order::place(&column, index, task_id) {
            st.execute(params![id, key]).map_err(sql)?;
        }
    }
    tx.execute("UPDATE tasks SET archived = 0 WHERE id = ?1", [task_id]).map_err(sql)?;
    tx.commit().map_err(sql)
}

/// Archive a card (left off the board) or bring it back. Returns its list.
pub fn set_archived(conn: &Connection, task_id: &str, archived: bool) -> Result<Option<i64>, String> {
    let list: Option<i64> = conn.query_row("SELECT list_id FROM tasks WHERE id = ?1", [task_id], |r| r.get(0)).optional().map_err(sql)?;
    if list.is_some() {
        super::hooks::touch(conn, task_id, list)?;
        conn.execute("UPDATE tasks SET archived = ?2 WHERE id = ?1", params![task_id, archived as i64]).map_err(sql)?;
    }
    Ok(list)
}

/// A card as a move needs it.
struct Moving {
    list_id: i64,
    can_write: bool,
    google: bool,
    board: Board,
    held: Held,
    named: Option<String>,
}

fn moving(conn: &Connection, task_id: &str) -> Result<Option<Moving>, String> {
    conn.query_row(
        "SELECT t.list_id, l.kind, l.can_write, l.board, t.status, t.completed, t.column_id FROM tasks t JOIN task_lists l ON l.id = t.list_id WHERE t.id = ?1",
        [task_id],
        |r| {
            let kind: String = r.get(1)?;
            let google = kind == "google";
            let status: Option<String> = r.get(4)?;
            Ok(Moving {
                list_id: r.get(0)?,
                can_write: r.get::<_, i64>(2)? != 0,
                google,
                board: Board::read(r.get::<_, Option<String>>(3)?.as_deref()),
                held: Held::of(status.as_deref(), r.get::<_, i64>(5)? != 0, google),
                named: r.get(6)?,
            })
        },
    )
    .optional()
    .map_err(sql)
}

fn internal(e: String) -> TaskError {
    TaskError::Internal(e)
}

/// Move a card to column `to` at `spot`: the task's new status written to
/// its list (CalDAV, Google or Rave's own) when it changes, then its order.
/// Returns the list's board.
pub async fn move_card(b: &Backends<'_>, pool: &db::pool::DbPoolManager, user: &str, task_id: &str, to: &str, spot: Spot) -> Result<BoardView, TaskError> {
    let id = task_id.to_string();
    let shared = db::pool::with_user_db(pool, user, move |c| super::shared::is_card(c, &id)).await.map_err(internal)?;
    if shared {
        let (id, to) = (task_id.to_string(), to.to_string());
        let view = db::pool::with_user_db(pool, user, move |c| {
            Ok(match super::shared::move_card(c, &id, &to, &spot)? {
                Ok(list) => load(c, list)?.ok_or(TaskError::NotFound),
                Err(e) => Err(e),
            })
        })
        .await
        .map_err(internal)??;
        super::shared::wake(user);
        return Ok(view);
    }
    let id = task_id.to_string();
    let m = db::pool::with_user_db(pool, user, move |c| moving(c, &id)).await.map_err(internal)?.ok_or(TaskError::NotFound)?;
    if !m.can_write {
        return Err(TaskError::ReadOnly);
    }
    let to_idx = m.board.columns.iter().position(|c| c.id == to).ok_or_else(|| TaskError::Invalid("Invalid column".into()))?;
    let patch = m.board.move_patch(to_idx, m.held, m.named.as_deref(), m.google);
    if !patch.is_empty() {
        super::update_with(b, pool, user, task_id, &patch).await?;
    }
    let (id, to, list) = (task_id.to_string(), to.to_string(), m.list_id);
    db::pool::with_user_db(pool, user, move |c| {
        place(c, list, &id, &to, &spot)?;
        load(c, list)
    })
    .await
    .map_err(internal)?
    .ok_or(TaskError::NotFound)
}

#[cfg(test)]
#[path = "board_tests.rs"]
mod tests;
