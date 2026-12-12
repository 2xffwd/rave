//! Board columns in the task tools (docs/tasks.md "Boards"): where each card
//! of a list shown as a board is (`list_tasks`), and moving a card to a
//! column (`create_task`, `update_task`) through the web's own route
//! (`PUT /api/tasks/{id}/place`, [`board::move_card`]), so the task's status,
//! X-RAVE-COLUMN, its list's server and a shared board's room change as when
//! the user drags the card.

use std::collections::HashMap;

use axum::extract::Path;
use axum::{Extension, Json};
use serde_json::{Value, json};

use super::{ToolCtx, ToolError, answer, cut, user_db};
use crate::routes;
use crate::tasks::board::{self, Board, Column, Role};
use crate::tasks::store;

/// A column's name as agents see it: its own, else its status's in English
/// (as the web names the default columns).
fn column_name(c: &Column) -> String {
    if !c.name.trim().is_empty() {
        return c.name.clone();
    }
    match c.role() {
        Some(Role::Todo) => "To do",
        Some(Role::InProgress) => "In progress",
        Some(Role::Done) => "Done",
        Some(Role::Cancelled) => "Cancelled",
        None => &c.id,
    }
    .to_string()
}

/// A list's board: its columns and where each card is.
pub(super) struct Places {
    columns: Vec<Column>,
    google: bool,
    /// Per column, the cards on the board (not archived) in order.
    order: Vec<Vec<String>>,
    /// Task id → its column (index) and whether it is archived.
    at: HashMap<String, (usize, bool)>,
}

impl Places {
    /// The board of a list (any list can be shown as one); `stored`: its layout.
    fn read(conn: &rusqlite::Connection, list_id: i64, stored: Option<&str>) -> Result<Places, String> {
        let google = store::list_kind(conn, list_id)?.as_deref() == Some("google");
        let b = Board::read(stored);
        let facts = board::facts(conn, list_id, google)?;
        let mut order = Vec::with_capacity(b.columns.len());
        let mut at = HashMap::new();
        for (c, col) in board::arrange(&b, &facts, google).into_iter().enumerate() {
            let mut shown = Vec::new();
            for i in col {
                let f = &facts[i];
                at.insert(f.id.clone(), (c, f.archived));
                if !f.archived {
                    shown.push(f.id.clone());
                }
            }
            order.push(shown);
        }
        Ok(Places { columns: b.columns, google, order, at })
    }

    /// The columns in order: id, name and the status a card there gets
    /// (null: a column of its own, the task stays open).
    pub(super) fn columns_json(&self) -> Value {
        self.columns.iter().map(|c| json!({ "id": c.id, "name": column_name(c), "status": c.role().map(|_| c.held(self.google).status()) })).collect()
    }

    /// Whether a task is archived (taken off the board).
    pub(super) fn archived(&self, id: &str) -> bool {
        self.at.get(id).is_some_and(|&(_, archived)| archived)
    }

    /// Add where the task is on the board to its row: `column`, `position`
    /// (from 1, top first) or `archived`. Nothing for a card not on the board
    /// (a done task on a board without a Done or Cancelled column).
    pub(super) fn mark(&self, row: &mut Value) {
        let Some(id) = row["id"].as_str().map(str::to_string) else { return };
        let Some(&(c, archived)) = self.at.get(&id) else { return };
        row["column"] = json!(self.columns[c].id);
        if archived {
            row["archived"] = json!(true);
        } else if let Some(p) = self.order[c].iter().position(|t| *t == id) {
            row["position"] = json!(p + 1);
        }
    }

    /// The column an agent names: by id, else by name in any case.
    fn pick(&self, want: &str) -> Result<usize, ToolError> {
        let want = want.trim();
        if let Some(i) = self.columns.iter().position(|c| c.id == want) {
            return Ok(i);
        }
        let lower = want.to_lowercase();
        let named: Vec<usize> = (0..self.columns.len()).filter(|&i| column_name(&self.columns[i]).trim().to_lowercase() == lower).collect();
        match named[..] {
            [i] => Ok(i),
            [] => Err(ToolError::quoting(
                "No such column on this list's board. Give one of its columns, by id or by name",
                json!({ "column": cut(want, 100).0, "columns": self.columns_json() }),
            )),
            _ => Err(ToolError::quoting(
                "More than one column of this list's board has this name. Give the column's id",
                json!({ "column": cut(want, 100).0, "columns": self.columns_json() }),
            )),
        }
    }
}

/// The boards of the lists that are shown as one (or have columns set), by
/// list id. `lists`: (id, view) of the lists wanted.
pub(super) async fn boards(ctx: &ToolCtx, lists: Vec<(i64, String)>) -> Result<HashMap<i64, Places>, ToolError> {
    user_db(ctx, move |c| {
        let mut out = HashMap::new();
        for (id, view) in lists {
            let Some(stored) = board::stored_layout(c, id)? else { continue };
            if view == "board" || stored.is_some() {
                out.insert(id, Places::read(c, id, stored.as_deref())?);
            }
        }
        Ok(out)
    })
    .await
}

/// Add where a task is on its list's board (column, position or archived)
/// to its row, when the list is shown as a board or has columns set, as
/// `list_tasks` does.
pub(super) async fn mark_row(ctx: &ToolCtx, row: &mut Value) -> Result<(), ToolError> {
    let Some(list) = row["list_id"].as_i64() else { return Ok(()) };
    let view = user_db(ctx, move |c| store::list(c, list)).await?.map(|l| l.view).unwrap_or_default();
    if let Some(p) = boards(ctx, vec![(list, view)]).await?.get(&list) {
        p.mark(row);
    }
    Ok(())
}

async fn board_of(ctx: &ToolCtx, list_id: i64) -> Result<Places, ToolError> {
    user_db(ctx, move |c| match board::stored_layout(c, list_id)? {
        Some(stored) => Ok(Some(Places::read(c, list_id, stored.as_deref())?)),
        None => Ok(None),
    })
    .await?
    .ok_or_else(|| ToolError::from("No such task list"))
}

/// The list a task is in.
pub(super) async fn list_of(ctx: &ToolCtx, task_id: &str) -> Result<i64, ToolError> {
    let id = task_id.to_string();
    user_db(ctx, move |c| store::stored(c, &id)).await?.map(|s| s.list_id).ok_or_else(|| ToolError::from("No such task"))
}

/// Where on the board a card is to go: `column` (an id or a name; none: the
/// column it is in), `position` (top or bottom of the column; default bottom).
pub(super) struct Target {
    column: Option<String>,
    top: bool,
}

impl Target {
    /// `None`: neither given, the card stays where it is.
    pub(super) fn of(column: Option<String>, position: Option<String>) -> Result<Option<Target>, ToolError> {
        let top = match position.as_deref().map(str::trim) {
            None => false,
            Some(p) if p.eq_ignore_ascii_case("top") => true,
            Some(p) if p.eq_ignore_ascii_case("bottom") => false,
            Some(_) => return Err("position must be top or bottom".into()),
        };
        let column = column.filter(|c| !c.trim().is_empty());
        Ok((column.is_some() || position.is_some()).then_some(Target { column, top }))
    }

    /// The column's id on the list's board, checked before anything is
    /// written (`None`: the card's own column, found when it moves).
    pub(super) async fn resolve(&self, ctx: &ToolCtx, list_id: i64) -> Result<Option<String>, ToolError> {
        match &self.column {
            None => Ok(None),
            Some(want) => {
                let p = board_of(ctx, list_id).await?;
                Ok(Some(p.columns[p.pick(want)?].id.clone()))
            }
        }
    }
}

/// Move a card to column `column` (an id; `None`: its own) at the target's
/// end of it, as the web's board does. Returns the task's row as
/// [`super::task_row`] makes it, with where it now is on the board.
pub(super) async fn place(ctx: &ToolCtx, task_id: &str, column: Option<String>, target: &Target) -> Result<Value, ToolError> {
    let list = list_of(ctx, task_id).await?;
    let p = board_of(ctx, list).await?;
    let to = match column {
        Some(c) => p.columns.iter().position(|col| col.id == c).ok_or_else(|| ToolError::from("No such column on this list's board"))?,
        None => p.at.get(task_id).map(|&(c, _)| c).ok_or_else(|| {
            ToolError::from("This task is not on its list's board (a done task on a board without a Done column): give a column")
        })?,
    };
    let before = if target.top { p.order[to].iter().find(|t| *t != task_id).cloned() } else { None };
    let body = serde_json::from_value(json!({ "column": p.columns[to].id, "before": before })).map_err(|e| ToolError::from(e.to_string()))?;
    let v = answer(
        routes::tasks::place_task(Extension(ctx.session.clone()), Extension(ctx.services.db_pool_manager.clone()), Path(task_id.to_string()), Json(body)).await,
    )
    .await?;
    // The board as the move left it: cards column by column, in order.
    let cards = v["cards"].as_array().cloned().unwrap_or_default();
    let card = cards.iter().find(|c| c["id"] == task_id).ok_or("The task is no longer on the board")?;
    let mut row = super::task_row(ctx, card);
    let mut shown = cards.iter().filter(|c| c["column"] == card["column"] && c["archived"] != true);
    row["column"] = card["column"].clone();
    if let Some(p) = shown.position(|c| c["id"] == task_id) {
        row["position"] = json!(p + 1);
    }
    Ok(row)
}

/// Archive a card (take it off its board) or bring it back to its column,
/// as the web's board does (the same route: on a shared board the card
/// changes in its room; hooks and the card's history see it). Returns the
/// task's row as [`super::task_row`] makes it, with where it now is.
pub(super) async fn set_archived(ctx: &ToolCtx, task_id: &str, archived: bool) -> Result<Value, ToolError> {
    let body = serde_json::from_value(json!({ "archived": archived })).map_err(|e| ToolError::from(e.to_string()))?;
    let v = answer(
        routes::tasks::place_task(Extension(ctx.session.clone()), Extension(ctx.services.db_pool_manager.clone()), Path(task_id.to_string()), Json(body)).await,
    )
    .await?;
    let cards = v["cards"].as_array().cloned().unwrap_or_default();
    let Some(card) = cards.iter().find(|c| c["id"] == task_id) else { return Ok(json!({ "id": task_id, "archived": archived })) };
    let mut row = super::task_row(ctx, card);
    mark_row(ctx, &mut row).await?;
    super::marks::mark_one(ctx, &mut row, card).await?;
    if card["archived"] == true {
        row["archived"] = json!(true);
    }
    Ok(row)
}

/// A column as an agent sets it: `id` keeps an existing one (and its cards),
/// none makes a new one; `status` what a card there gets.
#[derive(serde::Deserialize)]
pub(super) struct ColumnArg {
    id: Option<String>,
    #[serde(default)]
    name: String,
    status: Option<String>,
}

/// The board's role for a status as agents give it: the iCalendar status or
/// the web's role name, in any case (`None`: a column of its own).
fn role_of(status: Option<&str>) -> Result<Option<&'static str>, ToolError> {
    let Some(s) = status.map(str::trim).filter(|s| !s.is_empty()) else { return Ok(None) };
    match s.to_ascii_uppercase().replace('_', "-").as_str() {
        "NEEDS-ACTION" | "TODO" => Ok(Some("todo")),
        "IN-PROCESS" | "IN-PROGRESS" => Ok(Some("in_progress")),
        "COMPLETED" | "DONE" => Ok(Some("done")),
        "CANCELLED" | "CANCELED" => Ok(Some("cancelled")),
        _ => Err("status must be NEEDS-ACTION, IN-PROCESS, COMPLETED, CANCELLED or null".into()),
    }
}

/// Set a list's board columns, as *Edit columns* in the web does (the same
/// route, so a shared board's columns go to its room, for managers): the
/// columns in order; one left out is removed and its cards go to their
/// status's column. Returns the board's columns as `list_tasks` shows them.
pub(super) async fn set_columns(ctx: &ToolCtx, list_id: i64, columns: Vec<ColumnArg>) -> Result<Value, ToolError> {
    let mut input = Vec::with_capacity(columns.len());
    for c in &columns {
        input.push(json!({ "id": c.id.as_deref().map(str::trim).filter(|i| !i.is_empty()), "name": c.name, "role": role_of(c.status.as_deref())? }));
    }
    let body = serde_json::from_value(json!({ "columns": input })).map_err(|e| ToolError::from(e.to_string()))?;
    answer(routes::tasks::put_board(Extension(ctx.session.clone()), Extension(ctx.services.db_pool_manager.clone()), Path(list_id), Json(body)).await)
        .await
        .map_err(|e| ToolError {
            message: format!("{} (at most {} columns; one per status; a column without a status needs a name)", e.message, board::MAX_COLUMNS),
            ..e
        })?;
    let p = board_of(ctx, list_id).await?;
    Ok(json!({ "list_id": list_id, "columns": p.columns_json() }))
}

/// The id of the in-progress column (status IN-PROCESS) of a list's board.
pub(super) async fn in_progress_column(ctx: &ToolCtx, list_id: i64) -> Result<String, ToolError> {
    let p = board_of(ctx, list_id).await?;
    p.columns.iter().find(|c| c.role() == Some(Role::InProgress)).map(|c| c.id.clone()).ok_or_else(|| {
        ToolError::quoting("This list's board has no in-progress column (status IN-PROCESS). Give a column instead", json!({ "columns": p.columns_json() }))
    })
}
