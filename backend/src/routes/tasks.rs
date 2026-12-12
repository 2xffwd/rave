//! Tasks (see `crate::tasks`, docs/tasks.md).
//!
//! - `GET    /api/tasks/lists`                       the lists shown (a default list of Rave's own always exists)
//! - `POST   /api/tasks/lists`                       a list of Rave's own: `name`, `color`
//! - `PUT    /api/tasks/lists/{id}`                  `name` (Rave's own lists), `color`, `view` (list | board)
//! - `GET    /api/tasks/lists/{id}/board`            the list as a board: its columns and cards in order
//! - `PUT    /api/tasks/lists/{id}/board`            the board's columns: `columns: [{id?, name, role?}]` (in order;
//!   no id: a new column)
//! - `DELETE /api/tasks/lists/{id}`                  a list of Rave's own and its tasks
//! - `GET    /api/tasks?list_id=&status=&due_from=&due_to=&q=&label=&milestone=&number=`  tasks (`status`: open,
//!   completed or all; `q`: words in the title or notes, case-insensitive, and `label:`, `milestone:` and `#12`,
//!   at most 200 hits; `label`, `milestone`, `number`: the same without the limit)
//! - `POST   /api/tasks`                             create: `list_id`, `title`, `notes`, `due`, `due_all_day`,
//!   `due_zone`, `priority`, `parent_id`, `reminder_minutes`, `mail: {folder_id, uid}` (the mail it is made from), `assignees` (as PATCH)
//! - `PATCH  /api/tasks/{id}`                        change the fields given (`null` clears `due`, `parent_id`,
//!   `reminder_minutes`); `list_id` moves it; `assignees` (Matrix IDs of a
//!   shared board's members, or "me"; `[]`/`null`: no one) assigns it; `labels` (ids or names) and
//!   `milestone` (an id or name; `null`: none) as the list's board defines them (`routes::task_marks`);
//!   `links` (`[{type: blocks|blocked_by|related, card: number}]`, all of them; `[]`/`null`: none) to
//!   other cards of its list (`crate::tasks::links`)
//! - `DELETE /api/tasks/{id}`
//! - `GET    /api/tasks/{id}/mail`                   where the mail it was made from is now (`folder`, `uid`)
//! - `PUT    /api/tasks/{id}/place`                  a card on its list's board: `column` with `after`/`before` (card
//!   ids; neither: the bottom) moves it, `archived` takes it off the board or back; returns the board
//! - `PUT    /api/tasks/google/{account}`            Google Tasks on or off: `enabled`, `keep`
//! - `PUT    /api/tasks/google/{account}/lists/{list}` one Google list on or off: `enabled`, `keep`
//!
//! CalDAV task lists are switched on the account (`routes::calendar_caldav`).

use std::sync::Arc;

use axum::extract::{Path, Query};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::{Extension, Json};
use serde::{Deserialize, Deserializer};

use crate::auth::session::SessionState;
use crate::db;
use crate::error::AppError;
use crate::folder_cipher::{FolderCipher, FolderId};
use crate::tasks::board;
use crate::tasks::store::{self, Filter};
use crate::tasks::vtodo::{DueInput, MailLink, Patch};
use crate::tasks::{self as tasks, TaskError};

pub mod codes {
    pub const CONFLICT: &str = "TASK_CONFLICT";
    pub const READ_ONLY: &str = "TASK_READ_ONLY";
    pub const GONE: &str = "TASK_GONE";
    pub const MAIL_GONE: &str = "TASK_MAIL_GONE";
    pub const LIST_REMOTE: &str = "TASK_LIST_REMOTE";
    pub const UNAVAILABLE: &str = "TASKS_UNAVAILABLE";
    pub const NEEDS_SCOPE: &str = "TASKS_NEEDS_SCOPE";
    pub const LIMIT: &str = "TASK_LIMIT";
    pub const SERVER: &str = "TASK_SERVER";
    /// The task server could not be reached (no connection, or no answer in time).
    pub const SERVER_UNREACHABLE: &str = "TASK_SERVER_UNREACHABLE";
    pub const DISCOVERY: &str = "TASKS_DISCOVERY";
}

pub fn task_error(e: TaskError) -> AppError {
    use crate::calendar::http::codes as http_codes;
    match e {
        TaskError::NotFound => AppError::NotFound("No such task or list".to_string()),
        TaskError::ReadOnly => AppError::Status { status: StatusCode::FORBIDDEN, code: codes::READ_ONLY, message: "This list is read-only".to_string() },
        TaskError::Conflict { .. } => AppError::Status {
            status: StatusCode::CONFLICT,
            code: codes::CONFLICT,
            message: "The task was changed elsewhere meanwhile; its current version is shown".to_string(),
        },
        TaskError::Gone => AppError::Status { status: StatusCode::GONE, code: codes::GONE, message: "The task is no longer on the server".to_string() },
        TaskError::Invalid(m) => AppError::BadRequest(m).with_code(crate::error::codes::INVALID_SETTING),
        TaskError::Unavailable => AppError::ServiceUnavailable("This kind of task list is not available on this server".to_string()).with_code(codes::UNAVAILABLE),
        TaskError::NeedsScope => AppError::Status {
            status: StatusCode::FORBIDDEN,
            code: codes::NEEDS_SCOPE,
            message: "Approve Google Tasks for this account at Google first".to_string(),
        },
        TaskError::Limit => AppError::Status { status: StatusCode::FORBIDDEN, code: codes::LIMIT, message: "Too many tasks".to_string() },
        TaskError::Server(f) if matches!(f.code, http_codes::CONNECT | http_codes::TIMEOUT) => {
            AppError::Status { status: StatusCode::BAD_GATEWAY, code: codes::SERVER_UNREACHABLE, message: "Couldn't reach the task server".to_string() }
                .with_detail(f.code)
        }
        TaskError::Server(f) => AppError::Status { status: StatusCode::BAD_GATEWAY, code: codes::SERVER, message: "The task server refused this".to_string() }
            .with_detail(f.code),
        TaskError::Google(e) => {
            tracing::warn!(error = %e, "Google Tasks failed");
            AppError::Status { status: StatusCode::BAD_GATEWAY, code: codes::SERVER, message: "Google refused this".to_string() }
        }
        TaskError::Internal(e) => AppError::InternalError(e),
    }
}

fn db_err(e: String) -> AppError {
    AppError::InternalError(format!("Database error: {e}"))
}

fn double_option<'de, T: Deserialize<'de>, D: Deserializer<'de>>(d: D) -> Result<Option<Option<T>>, D::Error> {
    Option::<T>::deserialize(d).map(Some)
}

fn invalid(field: &str) -> AppError {
    AppError::BadRequest(format!("Invalid {field}")).with_code(crate::error::codes::INVALID_SETTING).with_detail(field.to_string())
}

// ---------------------------------------------------------------------------
// Lists
// ---------------------------------------------------------------------------

/// Fetch Google's changes in the background (at most once a minute).
fn google_soon(pool: &Arc<db::pool::DbPoolManager>, user: &str) {
    if let Some(g) = crate::calendar::google::global() {
        g.sync_soon(Arc::clone(pool), user);
    }
}

pub async fn lists(Extension(session): Extension<SessionState>, Extension(pool): Extension<Arc<db::pool::DbPoolManager>>) -> Result<Response, AppError> {
    let lists = db::pool::with_user_db(&pool, &session.user_hash, store::lists).await.map_err(db_err)?;
    google_soon(&pool, &session.user_hash);
    Ok(Json(serde_json::json!({ "lists": lists })).into_response())
}

#[derive(Deserialize)]
pub struct ListBody {
    name: Option<String>,
    color: Option<String>,
    view: Option<String>,
}

pub async fn create_list(
    Extension(session): Extension<SessionState>,
    Extension(pool): Extension<Arc<db::pool::DbPoolManager>>,
    Json(b): Json<ListBody>,
) -> Result<Response, AppError> {
    let name = b.name.as_deref().and_then(store::clean_list_name).ok_or_else(|| invalid("name"))?;
    let color = b.color.unwrap_or_else(|| "blue".to_string());
    store::check_color(&color).map_err(invalid)?;
    let made = db::pool::with_user_db(&pool, &session.user_hash, move |c| {
        let Some(id) = store::create_local_list(c, &name, &color)? else { return Ok(None) };
        store::list(c, id)
    })
    .await
    .map_err(db_err)?;
    let list = made.ok_or_else(|| task_error(TaskError::Limit))?;
    Ok((StatusCode::CREATED, Json(list)).into_response())
}

pub async fn update_list(
    Extension(session): Extension<SessionState>,
    Extension(pool): Extension<Arc<db::pool::DbPoolManager>>,
    Path(id): Path<i64>,
    Json(b): Json<ListBody>,
) -> Result<Response, AppError> {
    let name = match b.name.as_deref() {
        Some(n) => Some(store::clean_list_name(n).ok_or_else(|| invalid("name"))?),
        None => None,
    };
    if let Some(c) = &b.color {
        store::check_color(c).map_err(invalid)?;
    }
    if b.view.as_deref().is_some_and(|v| !matches!(v, "list" | "board")) {
        return Err(invalid("view"));
    }
    let user = session.user_hash.clone();
    let list = db::pool::with_user_db(&pool, &session.user_hash, move |c| {
        // A shared board's name is its title in the room (managers).
        if let Some(n) = name.as_deref()
            && store::list_kind(c, id)?.as_deref() == Some("matrix")
        {
            let mut p = serde_json::Map::new();
            p.insert("title".into(), serde_json::json!(n));
            if crate::tasks::shared::set_board_fields(c, id, p)?.is_ok() {
                crate::tasks::shared::wake(&user);
            }
        }
        if !store::update_list(c, id, name.as_deref(), b.color.as_deref(), b.view.as_deref())? {
            return Ok(None);
        }
        store::list(c, id)
    })
    .await
    .map_err(db_err)?
    .ok_or_else(|| task_error(TaskError::NotFound))?;
    Ok(Json(list).into_response())
}

pub async fn delete_list(
    Extension(session): Extension<SessionState>,
    Extension(pool): Extension<Arc<db::pool::DbPoolManager>>,
    Path(id): Path<i64>,
) -> Result<Response, AppError> {
    let (kind, deleted) = db::pool::with_user_db(&pool, &session.user_hash, move |c| {
        let kind = store::list_kind(c, id)?;
        let deleted = store::delete_local_list(c, id)?;
        Ok((kind, deleted))
    })
    .await
    .map_err(db_err)?;
    match (kind.as_deref(), deleted) {
        (None, _) => Err(task_error(TaskError::NotFound)),
        (Some("local"), true) => Ok(Json(serde_json::json!({ "status": "deleted" })).into_response()),
        _ => Err(AppError::BadRequest("A synced list is switched off on its account instead".to_string()).with_code(codes::LIST_REMOTE)),
    }
}

// ---------------------------------------------------------------------------
// Boards
// ---------------------------------------------------------------------------

pub async fn get_board(
    Extension(session): Extension<SessionState>,
    Extension(pool): Extension<Arc<db::pool::DbPoolManager>>,
    Path(id): Path<i64>,
) -> Result<Response, AppError> {
    let view = db::pool::with_user_db(&pool, &session.user_hash, move |c| board::load(c, id)).await.map_err(db_err)?;
    Ok(Json(view.ok_or_else(|| task_error(TaskError::NotFound))?).into_response())
}

#[derive(Deserialize)]
pub struct LayoutBody {
    columns: Vec<board::ColumnInput>,
}

pub async fn put_board(
    Extension(session): Extension<SessionState>,
    Extension(pool): Extension<Arc<db::pool::DbPoolManager>>,
    Path(id): Path<i64>,
    Json(b): Json<LayoutBody>,
) -> Result<Response, AppError> {
    if b.columns.len() > board::MAX_COLUMNS {
        return Err(invalid("columns"));
    }
    let user = session.user_hash.clone();
    let saved = db::pool::with_user_db(&pool, &session.user_hash, move |c| {
        let Some(stored) = board::stored_layout(c, id)? else { return Ok(None) };
        let layout = match board::with_columns(stored.as_deref(), &b.columns) {
            Ok(l) => l,
            Err(field) => return Ok(Some(Err(Err(field)))),
        };
        // A shared board's columns go to the room (managers).
        if store::list_kind(c, id)?.as_deref() == Some("matrix") {
            if let Err(e) = crate::tasks::shared::set_layout(c, id, &layout)? {
                return Ok(Some(Err(Ok(e))));
            }
            crate::tasks::shared::wake(&user);
        } else {
            board::save_layout(c, id, &layout)?;
        }
        Ok(Some(Ok(board::load(c, id)?)))
    })
    .await
    .map_err(db_err)?;
    match saved {
        None | Some(Ok(None)) => Err(task_error(TaskError::NotFound)),
        Some(Err(Err(field))) => Err(invalid(field)),
        Some(Err(Ok(e))) => Err(task_error(e)),
        Some(Ok(Some(view))) => Ok(Json(view).into_response()),
    }
}

#[derive(Deserialize)]
pub struct PlaceBody {
    column: Option<String>,
    after: Option<String>,
    before: Option<String>,
    archived: Option<bool>,
}

pub async fn place_task(
    Extension(session): Extension<SessionState>,
    Extension(pool): Extension<Arc<db::pool::DbPoolManager>>,
    Path(id): Path<String>,
    Json(b): Json<PlaceBody>,
) -> Result<Response, AppError> {
    let user = session.user_hash.clone();
    if let Some(column) = b.column {
        let view = board::move_card(&tasks::Backends::global(), &pool, &user, &id, &column, board::Spot { after: b.after, before: b.before })
            .await
            .map_err(task_error)?;
        if b.archived != Some(true) {
            return Ok(Json(view).into_response());
        }
    }
    let Some(archived) = b.archived else { return Err(invalid("column")) };
    let u = user.clone();
    let view = db::pool::with_user_db(&pool, &user, move |c| {
        let list = if crate::tasks::shared::is_card(c, &id)? {
            match crate::tasks::shared::set_archived(c, &id, archived)? {
                Ok(list) => {
                    crate::tasks::shared::wake(&u);
                    list
                }
                Err(e) => return Ok(Err(e)),
            }
        } else {
            let Some(list) = board::set_archived(c, &id, archived)? else { return Ok(Err(TaskError::NotFound)) };
            list
        };
        Ok(board::load(c, list)?.ok_or(TaskError::NotFound))
    })
    .await
    .map_err(db_err)?
    .map_err(task_error)?;
    Ok(Json(view).into_response())
}

// ---------------------------------------------------------------------------
// Tasks
// ---------------------------------------------------------------------------

#[derive(Deserialize, Default)]
pub struct TasksQuery {
    pub list_id: Option<i64>,
    pub status: Option<String>,
    pub due_from: Option<String>,
    pub due_to: Option<String>,
    pub q: Option<String>,
    /// Tasks with this label, this milestone (`none`, `open`: any open one),
    /// this card number (as `label:`, `milestone:` and `#12` in `q`, but
    /// without the search's limit).
    pub label: Option<String>,
    pub milestone: Option<String>,
    pub number: Option<i64>,
}

/// A name for a search operator (quoted; quotes in it dropped).
fn operand(v: &str) -> String {
    format!("\"{}\"", v.replace('"', "").trim())
}

/// Hits a search returns at most.
const SEARCH_LIMIT: i64 = 200;

fn check_day(d: &Option<String>, field: &'static str) -> Result<(), AppError> {
    match d {
        Some(v) if chrono::NaiveDate::parse_from_str(v, "%Y-%m-%d").is_err() => Err(invalid(field)),
        _ => Ok(()),
    }
}

pub async fn list_tasks(
    Extension(session): Extension<SessionState>,
    Extension(pool): Extension<Arc<db::pool::DbPoolManager>>,
    Query(q): Query<TasksQuery>,
) -> Result<Response, AppError> {
    check_day(&q.due_from, "due_from")?;
    check_day(&q.due_to, "due_to")?;
    if q.status.as_deref().is_some_and(|s| !matches!(s, "open" | "completed" | "all")) {
        return Err(invalid("status"));
    }
    let search = q.q.filter(|s| !s.trim().is_empty());
    if search.as_ref().is_some_and(|s| s.chars().count() > 200) {
        return Err(invalid("q"));
    }
    let limit = search.is_some().then_some(SEARCH_LIMIT);
    let mut ops: Vec<String> = Vec::new();
    if let Some(l) = q.label.as_deref().filter(|l| !l.trim().is_empty()) {
        ops.push(format!("label:{}", operand(l)));
    }
    if let Some(m) = q.milestone.as_deref().filter(|m| !m.trim().is_empty()) {
        ops.push(format!("milestone:{}", operand(m)));
    }
    if let Some(n) = q.number {
        ops.push(format!("#{n}"));
    }
    if ops.iter().any(|o| o.chars().count() > 200) {
        return Err(invalid("label"));
    }
    let search = match (search, ops.is_empty()) {
        (s, true) => s,
        (s, false) => Some(format!("{} {}", s.unwrap_or_default(), ops.join(" ")).trim().to_string()),
    };
    let f = Filter { list_id: q.list_id, status: q.status, due_from: q.due_from, due_to: q.due_to, q: search, limit };
    let tasks = db::pool::with_user_db(&pool, &session.user_hash, move |c| store::tasks(c, &f)).await.map_err(db_err)?;
    Ok(Json(serde_json::json!({ "tasks": tasks })).into_response())
}

#[derive(Deserialize)]
pub struct MailRef {
    pub folder_id: FolderId,
    pub uid: u32,
}

#[derive(Deserialize, Default)]
pub struct TaskBody {
    #[serde(default)]
    pub chat_reminder: bool,
    pub list_id: Option<i64>,
    pub title: Option<String>,
    pub notes: Option<String>,
    /// Text added to the notes as they are when the change is written (a
    /// change only; not with `notes`).
    pub notes_append: Option<String>,
    #[serde(default, deserialize_with = "double_option")]
    pub due: Option<Option<String>>,
    pub due_all_day: Option<bool>,
    #[serde(default, deserialize_with = "double_option")]
    pub due_zone: Option<Option<String>>,
    pub priority: Option<i64>,
    pub completed: Option<bool>,
    #[serde(default, deserialize_with = "double_option")]
    pub parent_id: Option<Option<String>>,
    #[serde(default, deserialize_with = "double_option")]
    pub reminder_minutes: Option<Option<i64>>,
    pub mail: Option<MailRef>,
    /// Who it is assigned to (update only): Matrix IDs of a shared board's
    /// members or "me"; `[]` or `null` unassigns it.
    #[serde(default, deserialize_with = "double_option")]
    pub assignees: Option<Option<Vec<String>>>,
    /// Its labels (ids or names of the board's labels); `[]` or `null`: none.
    #[serde(default, deserialize_with = "double_option")]
    pub labels: Option<Option<Vec<String>>>,
    /// Its milestone (an id or name of the board's milestones); `null`: none.
    #[serde(default, deserialize_with = "double_option")]
    pub milestone: Option<Option<String>>,
    /// Its links to other cards of its list (all of them); `[]` or `null`: none.
    #[serde(default, deserialize_with = "double_option")]
    pub links: Option<Option<Vec<crate::tasks::links::LinkInput>>>,
    /// Links to add and to take away, on its links as they are then (others'
    /// changes made meanwhile stay); not with `links`.
    #[serde(default)]
    pub links_add: Option<Vec<crate::tasks::links::LinkInput>>,
    #[serde(default)]
    pub links_remove: Option<Vec<crate::tasks::links::LinkInput>>,
    /// Labels (ids or names) to add and to take away, as for links; not with `labels`.
    #[serde(default)]
    pub labels_add: Option<Vec<String>>,
    #[serde(default)]
    pub labels_remove: Option<Vec<String>>,
}

/// Set the links a body asks for (`crate::tasks::links`): all of them, or a change.
async fn set_links(pool: &db::pool::DbPoolManager, session: &SessionState, id: &str, b: &TaskBody) -> Result<Option<store::TaskView>, AppError> {
    use crate::tasks::links::LinksWant;
    let want = match (&b.links, &b.links_add, &b.links_remove) {
        (None, None, None) => return Ok(None),
        (Some(all), None, None) => LinksWant::All(all.clone().unwrap_or_default()),
        (None, add, remove) => LinksWant::Change { add: add.clone().unwrap_or_default(), remove: remove.clone().unwrap_or_default() },
        _ => return Err(AppError::BadRequest("links goes without links_add and links_remove".to_string())),
    };
    crate::tasks::links::set(&tasks::Backends::global(), pool, &session.user_hash, id, &want).await.map(Some).map_err(task_error)
}

/// Set the labels and milestone a body asks for (`crate::tasks::marks`).
async fn set_marks(pool: &db::pool::DbPoolManager, session: &SessionState, id: &str, b: &TaskBody) -> Result<Option<store::TaskView>, AppError> {
    use crate::tasks::marks::LabelsWant;
    let labels = match (&b.labels, &b.labels_add, &b.labels_remove) {
        (None, None, None) => None,
        (Some(all), None, None) => Some(LabelsWant::All(all.clone().unwrap_or_default())),
        (None, add, remove) => Some(LabelsWant::Change { add: add.clone().unwrap_or_default(), remove: remove.clone().unwrap_or_default() }),
        _ => return Err(AppError::BadRequest("labels goes without labels_add and labels_remove".to_string())),
    };
    if labels.is_none() && b.milestone.is_none() {
        return Ok(None);
    }
    let milestone = b.milestone.as_ref().map(|m| m.as_deref());
    crate::tasks::marks::set_with(&tasks::Backends::global(), pool, &session.user_hash, id, labels, milestone).await.map(Some).map_err(task_error)
}

/// The patch a body asks for (the parent by its Rave id, the mail by its
/// folder id: both looked up).
async fn patch_of(pool: &db::pool::DbPoolManager, session: &SessionState, b: &TaskBody, list: Option<i64>) -> Result<Patch, AppError> {
    let mut p = Patch { title: b.title.clone(), notes: b.notes.clone(), notes_append: b.notes_append.clone(), priority: b.priority, completed: b.completed, ..Patch::default() };
    if let Some(due) = &b.due {
        p.due = Some(due.as_ref().filter(|d| !d.trim().is_empty()).map(|d| DueInput {
            value: d.trim().to_string(),
            all_day: b.due_all_day.unwrap_or(d.trim().len() == 10),
            zone: b.due_zone.clone().flatten(),
        }));
    }
    p.reminder_minutes = b.reminder_minutes;
    if let Some(parent) = &b.parent_id {
        p.parent_uid = Some(match parent {
            None => None,
            Some(pid) => {
                let pid = pid.clone();
                let found = db::pool::with_user_db(pool, &session.user_hash, move |c| store::stored(c, &pid)).await.map_err(db_err)?;
                match found {
                    Some(s) if list.is_none_or(|l| l == s.list_id) => Some(s.uid),
                    _ => return Err(invalid("parent_id")),
                }
            }
        });
    }
    if let Some(m) = &b.mail {
        let folder = FolderCipher::new(&session.folder_key).decrypt(&m.folder_id)?;
        let uid = m.uid;
        let f = folder.clone();
        let msg = db::pool::with_user_db(pool, &session.user_hash, move |c| db::messages::get_single_message(c, &f, uid)).await.map_err(db_err)?;
        let message_id = msg.and_then(|m| m.message_id).map(|m| crate::calendar::ics::clip_chars(m.trim(), 998)).filter(|m| !m.is_empty());
        p.mail = Some(Some(MailLink { message_id, folder: Some(folder), uid: Some(uid) }));
    }
    p.check().map_err(invalid)?;
    Ok(p)
}

pub async fn create_task(
    Extension(session): Extension<SessionState>,
    Extension(pool): Extension<Arc<db::pool::DbPoolManager>>,
    Json(b): Json<TaskBody>,
) -> Result<Response, AppError> {
    let list = match b.list_id {
        Some(l) => l,
        None => db::pool::with_user_db(&pool, &session.user_hash, store::ensure_default_list).await.map_err(db_err)?,
    };
    if b.notes_append.is_some() {
        return Err(invalid("notes_append"));
    }
    let patch = patch_of(&pool, &session, &b, Some(list)).await?;
    if patch.title.as_deref().is_none_or(|t| t.trim().is_empty()) {
        return Err(invalid("title"));
    }
    // Assignees are checked before the task is made, then set on it (on a
    // shared board in the card's first event).
    let who = b.assignees.clone().flatten().unwrap_or_default();
    if !who.is_empty() {
        tasks::check_assignees(&pool, &session.user_hash, list, &who).await.map_err(task_error)?;
    }
    let mut task = tasks::create_assigned(&pool, &session.user_hash, list, &patch, &who).await.map_err(task_error)?;
    if let Some(t) = set_marks(&pool, &session, &task.id, &b).await? {
        task = t;
    }
    if let Some(t) = set_links(&pool, &session, &task.id, &b).await? {
        task = t;
    }
    if b.chat_reminder {
        let id = task.id.clone();
        db::pool::with_user_db(&pool, &session.user_hash, move |conn| {
            conn.execute("INSERT INTO chat_reminders(task) VALUES (?)", [id]).map(|_| ()).map_err(|e| e.to_string())
        }).await.map_err(db_err)?;
    }
    Ok((StatusCode::CREATED, Json(task)).into_response())
}

pub async fn update_task(
    Extension(session): Extension<SessionState>,
    Extension(pool): Extension<Arc<db::pool::DbPoolManager>>,
    Path(id): Path<String>,
    Json(b): Json<TaskBody>,
) -> Result<Response, AppError> {
    if b.title.as_deref().is_some_and(|t| t.trim().is_empty()) {
        return Err(invalid("title"));
    }
    let current_list = {
        let id = id.clone();
        db::pool::with_user_db(&pool, &session.user_hash, move |c| store::stored(c, &id)).await.map_err(db_err)?.map(|s| s.list_id)
    };
    let current_list = current_list.ok_or_else(|| task_error(TaskError::NotFound))?;
    let patch = patch_of(&pool, &session, &b, Some(b.list_id.unwrap_or(current_list))).await?;
    let mut task = match b.list_id {
        Some(to) if to != current_list => tasks::move_to(&pool, &session.user_hash, &id, to, &patch).await,
        _ => tasks::update(&pool, &session.user_hash, &id, &patch).await,
    }
    .map_err(task_error)?;
    if let Some(who) = &b.assignees {
        task = tasks::assign(&pool, &session.user_hash, &task.id, who.as_deref().unwrap_or_default()).await.map_err(task_error)?;
    }
    if let Some(t) = set_marks(&pool, &session, &task.id, &b).await? {
        task = t;
    }
    if let Some(t) = set_links(&pool, &session, &task.id, &b).await? {
        task = t;
    }
    Ok(Json(task).into_response())
}

pub async fn delete_task(
    Extension(session): Extension<SessionState>,
    Extension(pool): Extension<Arc<db::pool::DbPoolManager>>,
    Path(id): Path<String>,
) -> Result<Response, AppError> {
    tasks::delete(&pool, &session.user_hash, &id).await.map_err(task_error)?;
    Ok(Json(serde_json::json!({ "status": "deleted" })).into_response())
}

pub async fn task_mail(
    Extension(session): Extension<SessionState>,
    Extension(pool): Extension<Arc<db::pool::DbPoolManager>>,
    Path(id): Path<String>,
) -> Result<Response, AppError> {
    let found = db::pool::with_user_db(&pool, &session.user_hash, move |c| {
        let Some(t) = store::task(c, &id)? else { return Ok(None) };
        Ok(Some(tasks::find_mail(c, &t)?))
    })
    .await
    .map_err(db_err)?
    .ok_or_else(|| task_error(TaskError::NotFound))?;
    match found {
        Some((folder, uid)) => {
            let folder_id = FolderCipher::new(&session.folder_key).encrypt(&folder);
            Ok(Json(serde_json::json!({ "folder": folder, "folder_id": folder_id, "uid": uid })).into_response())
        }
        None => Err(AppError::NotFound("The email is no longer there".to_string()).with_code(codes::MAIL_GONE)),
    }
}

// ---------------------------------------------------------------------------
// Google
// ---------------------------------------------------------------------------

#[derive(Deserialize)]
pub struct SwitchBody {
    pub enabled: bool,
    /// Switching off: keep the tasks in Rave as a list of its own (default).
    #[serde(default = "yes")]
    pub keep: bool,
}

fn yes() -> bool {
    true
}

fn google() -> Result<crate::tasks::google::GoogleTasks<'static>, AppError> {
    crate::calendar::google::global()
        .map(|g| crate::tasks::google::GoogleTasks::new(g))
        .ok_or_else(|| AppError::ServiceUnavailable("Google is not set up on this server".to_string()).with_code(codes::UNAVAILABLE))
}

async fn google_view(pool: &db::pool::DbPoolManager, user: &str, account: i64) -> Result<crate::tasks::google::GoogleTasksView, AppError> {
    db::pool::with_user_db(pool, user, move |c| crate::tasks::google::view(c, account)).await.map_err(db_err)
}

pub async fn set_google(
    Extension(session): Extension<SessionState>,
    Extension(pool): Extension<Arc<db::pool::DbPoolManager>>,
    Path(account): Path<i64>,
    Json(b): Json<SwitchBody>,
) -> Result<Response, AppError> {
    let needs_scope = google()?.set_enabled(&pool, &session.user_hash, account, b.enabled, b.keep).await.map_err(task_error)?;
    let view = google_view(&pool, &session.user_hash, account).await?;
    Ok(Json(serde_json::json!({ "tasks": view, "needs_scope": needs_scope })).into_response())
}

pub async fn set_google_list(
    Extension(session): Extension<SessionState>,
    Extension(pool): Extension<Arc<db::pool::DbPoolManager>>,
    Path((account, list)): Path<(i64, i64)>,
    Json(b): Json<SwitchBody>,
) -> Result<Response, AppError> {
    let found = google()?.set_list(&pool, &session.user_hash, account, list, b.enabled, b.keep).await.map_err(task_error)?;
    if !found {
        return Err(task_error(TaskError::NotFound));
    }
    let view = google_view(&pool, &session.user_hash, account).await?;
    Ok(Json(serde_json::json!({ "tasks": view, "needs_scope": view.status.as_deref() == Some("needs_scope") })).into_response())
}

#[cfg(test)]
mod unit_tests {
    use super::*;
    use crate::calendar::http::{codes as http_codes, FetchFail};

    fn code_of(e: TaskError) -> &'static str {
        task_error(e).error_code()
    }

    #[test]
    fn a_server_out_of_reach_is_not_a_refusal() {
        assert_eq!(code_of(TaskError::Server(FetchFail::new(http_codes::CONNECT))), codes::SERVER_UNREACHABLE);
        assert_eq!(code_of(TaskError::Server(FetchFail::new(http_codes::TIMEOUT))), codes::SERVER_UNREACHABLE);
        assert_eq!(code_of(TaskError::Server(FetchFail::new(http_codes::HTTP_STATUS))), codes::SERVER);
    }
}
