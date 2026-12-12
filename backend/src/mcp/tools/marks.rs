//! Labels, milestones and card numbers in the task tools (docs/tasks.md
//! "Labels, milestones and numbers"): `list_tasks` shows a task's number,
//! labels and milestone by name and the lists' definitions, and filters by
//! them; `create_task` and `update_task` set them; `set_board_labels`,
//! `set_board_milestones` and `release_board` change the definitions (and
//! release archives the Done cards) through the web's own routes
//! (`routes::task_marks`), so a shared board's go to its room, for managers
//! only. Names come from the board (on a shared board, from other members):
//! they reach the agent only inside the untrusted block.

use std::collections::HashMap;

use axum::extract::Path;
use axum::{Extension, Json};
use serde::Deserialize;
use serde_json::{Value, json};

use super::{ToolCtx, ToolError, answer, user_db};
use crate::routes;
use crate::tasks::marks::{self, Marks};

/// The labels and milestones of the lists `ids`.
pub(super) async fn of_lists(ctx: &ToolCtx, ids: Vec<i64>) -> Result<HashMap<i64, Marks>, ToolError> {
    user_db(ctx, move |c| {
        let mut out = HashMap::new();
        for id in ids {
            out.insert(id, marks::of_list(c, id)?);
        }
        Ok(out)
    })
    .await
}

/// A list's labels and milestones as agents see them (none: left out).
pub(super) fn list_json(row: &mut Value, m: &Marks) {
    if !m.labels.is_empty() {
        row["labels"] = m.labels.iter().map(|l| json!({ "id": l.id, "name": l.name, "color": l.color })).collect();
    }
    if !m.milestones.is_empty() {
        row["milestones"] = m.milestones.iter().map(|x| json!({ "id": x.id, "name": x.name, "date": x.date, "state": x.state })).collect();
    }
}

/// Add a task's number, labels and milestone (by name) to its row; labels
/// the board does not define are left out.
pub(super) fn mark(row: &mut Value, t: &Value, m: Option<&Marks>) {
    if let Some(n) = t["number"].as_i64() {
        row["number"] = json!(n);
    }
    let Some(m) = m else { return };
    let labels: Vec<&str> = t["labels"].as_array().into_iter().flatten().filter_map(|id| m.label(id.as_str()?)).map(|l| l.name.as_str()).collect();
    if !labels.is_empty() {
        row["labels"] = json!(labels);
    }
    if let Some(ms) = t["milestone"].as_str().and_then(|id| m.milestone(id)) {
        row["milestone"] = json!(ms.name);
    }
}

/// [`mark`] for one task row (its list's definitions read for it).
pub(super) async fn mark_one(ctx: &ToolCtx, row: &mut Value, t: &Value) -> Result<(), ToolError> {
    let Some(list) = t["list_id"].as_i64() else { return Ok(()) };
    let m = of_lists(ctx, vec![list]).await?;
    mark(row, t, m.get(&list));
    Ok(())
}

/// A label as an agent sets it: `id` keeps an existing one, none makes a
/// new one.
#[derive(Deserialize)]
pub(super) struct LabelArg {
    id: Option<String>,
    #[serde(default)]
    name: String,
    color: Option<String>,
}

#[derive(Deserialize)]
pub(super) struct MilestoneArg {
    id: Option<String>,
    #[serde(default)]
    name: String,
    date: Option<String>,
    released: Option<bool>,
}

fn defs(v: &Value, list_id: i64) -> Value {
    let mut out = json!({ "list_id": list_id });
    let labels: Vec<Value> = v["labels"].as_array().cloned().unwrap_or_default();
    let milestones: Vec<Value> = v["milestones"].as_array().cloned().unwrap_or_default();
    out["labels"] = labels.iter().map(|l| json!({ "id": l["id"], "name": l["name"], "color": l["color"] })).collect();
    out["milestones"] = milestones.iter().map(|m| json!({ "id": m["id"], "name": m["name"], "date": m["date"], "state": m["state"] })).collect();
    out
}

/// Set a list's labels, as the board's Labels editor does.
pub(super) async fn set_labels(ctx: &ToolCtx, list_id: i64, labels: Vec<LabelArg>) -> Result<Value, ToolError> {
    let input: Vec<Value> = labels
        .iter()
        .map(|l| json!({ "id": l.id.as_deref().map(str::trim).filter(|i| !i.is_empty()), "name": l.name, "color": l.color.as_deref().map(|c| c.trim().to_lowercase()) }))
        .collect();
    let body = serde_json::from_value(json!({ "labels": input })).map_err(|e| ToolError::from(e.to_string()))?;
    let v = answer(routes::task_marks::put_labels(Extension(ctx.session.clone()), Extension(ctx.services.db_pool_manager.clone()), Path(list_id), Json(body)).await)
        .await
        .map_err(|e| ToolError {
            message: format!(
                "{} (at most {} labels, names up to {} characters and different from each other, colours: {})",
                e.message,
                marks::MAX_LABELS,
                marks::MAX_NAME_CHARS,
                marks::LABEL_COLORS.join(", ")
            ),
            ..e
        })?;
    Ok(defs(&v, list_id))
}

/// Set a list's milestones, as the board's Milestones editor does.
pub(super) async fn set_milestones(ctx: &ToolCtx, list_id: i64, milestones: Vec<MilestoneArg>) -> Result<Value, ToolError> {
    let input: Vec<Value> = milestones
        .iter()
        .map(|m| {
            json!({
                "id": m.id.as_deref().map(str::trim).filter(|i| !i.is_empty()),
                "name": m.name,
                "date": m.date,
                "state": if m.released == Some(true) { marks::RELEASED } else { marks::OPEN },
            })
        })
        .collect();
    let body = serde_json::from_value(json!({ "milestones": input })).map_err(|e| ToolError::from(e.to_string()))?;
    let v = answer(
        routes::task_marks::put_milestones(Extension(ctx.session.clone()), Extension(ctx.services.db_pool_manager.clone()), Path(list_id), Json(body)).await,
    )
    .await
    .map_err(|e| ToolError {
        message: format!(
            "{} (at most {} milestones, names up to {} characters and different from each other, dates YYYY-MM-DD)",
            e.message,
            marks::MAX_MILESTONES,
            marks::MAX_NAME_CHARS
        ),
        ..e
    })?;
    Ok(defs(&v, list_id))
}

/// *Archive done as release…* (the web's own route, so on a shared board
/// only managers, and its cards change in its room): every card in the
/// board's Done column gets the milestone (an id or name; a new name makes
/// one) and is archived (only cards with this milestone or none; others
/// stay in Done), and the milestone is marked released on `date`
/// (default: the one it has, else today). Returns how many cards were
/// archived and the milestone.
pub(super) async fn release(ctx: &ToolCtx, list_id: i64, milestone: &str, date: Option<String>) -> Result<Value, ToolError> {
    let body = serde_json::from_value(json!({ "milestone": milestone, "date": date })).map_err(|e| ToolError::from(e.to_string()))?;
    let v = answer(routes::task_marks::release(Extension(ctx.session.clone()), Extension(ctx.services.db_pool_manager.clone()), Path(list_id), Json(body)).await)
        .await
        .map_err(|e| ToolError { message: format!("{} (milestone: a name up to {} characters or an id, date YYYY-MM-DD)", e.message, marks::MAX_NAME_CHARS), ..e })?;
    let want = milestone.trim();
    let all = v["board"]["milestones"].as_array().cloned().unwrap_or_default();
    let found = all
        .iter()
        .find(|m| m["id"] == want)
        .or_else(|| all.iter().find(|m| m["name"].as_str().is_some_and(|n| n.to_lowercase() == want.to_lowercase())));
    Ok(json!({
        "list_id": list_id,
        "archived": v["archived"],
        "milestone": found.map(|m| json!({ "id": m["id"], "name": m["name"], "released": m["date"], "state": m["state"] })),
    }))
}
