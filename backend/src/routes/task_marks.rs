//! Labels, milestones and card numbers on boards (see `crate::tasks::marks`,
//! docs/tasks.md "Labels, milestones and numbers").
//!
//! - `PUT  /api/tasks/lists/{id}/labels`      `labels: [{id?, name, color}]` (all of them, in order; no id: a new one);
//!   returns the board
//! - `PUT  /api/tasks/lists/{id}/milestones`  `milestones: [{id?, name, date?, state?: open|released}]`; returns the board
//! - `POST /api/tasks/lists/{id}/release`     *Archive done as release…* (the Done cards of this milestone or none): `milestone` (an id or name; a new name makes
//!   one), `date?`; returns `{board, archived}`
//!
//! On a shared board only managers change these (403 otherwise). A task's
//! labels and milestone are set with `PATCH /api/tasks/{id}` (`labels`,
//! `milestone`).

use std::sync::Arc;

use axum::extract::Path;
use axum::response::{IntoResponse, Response};
use axum::{Extension, Json};
use serde::Deserialize;

use super::tasks::task_error;
use crate::auth::session::SessionState;
use crate::db;
use crate::error::AppError;
use crate::tasks::marks::{self, DefError, LabelInput, MilestoneInput};
use crate::tasks::Backends;

fn def_error(e: DefError) -> AppError {
    match e {
        DefError::Field(f) => AppError::BadRequest(format!("Invalid {f}")).with_code(crate::error::codes::INVALID_SETTING).with_detail(f.to_string()),
        DefError::Task(e) => task_error(e),
    }
}

#[derive(Deserialize)]
pub struct LabelsBody {
    labels: Vec<LabelInput>,
}

pub async fn put_labels(
    Extension(session): Extension<SessionState>,
    Extension(pool): Extension<Arc<db::pool::DbPoolManager>>,
    Path(id): Path<i64>,
    Json(b): Json<LabelsBody>,
) -> Result<Response, AppError> {
    let view = marks::set_labels(&Backends::global(), &pool, &session.user_hash, id, b.labels).await.map_err(def_error)?;
    Ok(Json(view).into_response())
}

#[derive(Deserialize)]
pub struct MilestonesBody {
    milestones: Vec<MilestoneInput>,
}

pub async fn put_milestones(
    Extension(session): Extension<SessionState>,
    Extension(pool): Extension<Arc<db::pool::DbPoolManager>>,
    Path(id): Path<i64>,
    Json(b): Json<MilestonesBody>,
) -> Result<Response, AppError> {
    let view = marks::set_milestones(&pool, &session.user_hash, id, b.milestones).await.map_err(def_error)?;
    Ok(Json(view).into_response())
}

#[derive(Deserialize)]
pub struct ReleaseBody {
    milestone: String,
    #[serde(default)]
    date: Option<String>,
}

pub async fn release(
    Extension(session): Extension<SessionState>,
    Extension(pool): Extension<Arc<db::pool::DbPoolManager>>,
    Path(id): Path<i64>,
    Json(b): Json<ReleaseBody>,
) -> Result<Response, AppError> {
    let date = b.date.as_deref().map(str::trim).filter(|d| !d.is_empty());
    let (board, archived) = marks::release(&pool, &session.user_hash, id, &b.milestone, date).await.map_err(def_error)?;
    Ok(Json(serde_json::json!({ "board": board, "archived": archived })).into_response())
}
