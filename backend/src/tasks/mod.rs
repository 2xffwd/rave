//! Tasks: lists of Rave's own, CalDAV task lists (VTODO) of calendar &
//! contacts accounts, and Google Tasks lists, in one view (docs/tasks.md).
//!
//! - [`vtodo`]: reading and writing VTODOs line by line.
//! - [`store`]: the database (`task_lists`, `tasks`, V103), detaching.
//! - [`caldav`], [`google`]: the two kinds of synced lists.
//! - [`board`], [`order`]: a list shown as a Kanban board (columns, card order).
//! - [`shared`]: a board shared through a Matrix room (lists of kind `matrix`).
//! - [`seen`]: what others changed on a shared board since the user last looked.
//! - This module: creating, changing, moving and deleting a task in
//!   whichever kind of list it is, and the three-way merge used when a
//!   server changed a task since Rave read it.
//!
//! Every task keeps its iCalendar object, so a task moves between kinds of
//! lists, and a synced list that goes away carries on as a list of Rave's own.

pub mod activity;
pub mod board;
pub mod caldav;
pub mod comments;
pub mod digest;
pub mod google;
pub mod hooks;
pub mod links;
pub mod marks;
pub mod order;
pub mod seen;
pub mod shared;
pub mod store;
pub mod vtodo;

use std::fmt;

use crate::calendar::http::FetchFail;
use crate::db;
use store::{ListTarget, RemoteRef, Stored, TaskView};
use vtodo::{Patch, Todo};

/// Why a task was not written.
#[derive(Debug, Clone, PartialEq)]
pub enum TaskError {
    NotFound,
    /// A list the server does not let the user write to.
    ReadOnly,
    /// Changed on the server meanwhile, in a field the user changed too. The
    /// server's copy, when fetched, is stored by the caller.
    Conflict { fresh: Option<(RemoteRef, String)> },
    /// Gone on the server (removed here too).
    Gone,
    Invalid(String),
    /// CalDAV or Google is not set up on this server (or in demo mode).
    Unavailable,
    /// The Google grant lacks the Tasks scope.
    NeedsScope,
    /// Too many tasks in the list, or too much for the account.
    Limit,
    /// The CalDAV server failed or refused.
    Server(FetchFail),
    /// Google failed or refused.
    Google(String),
    Internal(String),
}

impl fmt::Display for TaskError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            TaskError::Server(x) => write!(f, "{}", x.code),
            TaskError::Google(e) | TaskError::Internal(e) | TaskError::Invalid(e) => write!(f, "{e}"),
            other => write!(f, "{other:?}"),
        }
    }
}

impl From<FetchFail> for TaskError {
    fn from(f: FetchFail) -> Self {
        TaskError::Server(f)
    }
}

impl From<crate::calendar::caldav_accounts::edit::EditError> for TaskError {
    fn from(e: crate::calendar::caldav_accounts::edit::EditError) -> Self {
        use crate::calendar::caldav_accounts::edit::EditError as E;
        match e {
            E::NotFound => TaskError::NotFound,
            E::ReadOnly | E::NotOrganizer => TaskError::ReadOnly,
            E::Conflict => TaskError::Conflict { fresh: None },
            E::Invalid(s) => TaskError::Invalid(s),
            E::Server(f) => TaskError::Server(f),
            E::Internal(s) => TaskError::Internal(s),
        }
    }
}

impl From<vtodo::ApplyError> for TaskError {
    fn from(e: vtodo::ApplyError) -> Self {
        match e {
            vtodo::ApplyError::Unreadable => TaskError::Invalid("The task's iCalendar object cannot be read".into()),
            vtodo::ApplyError::Invalid(f) => TaskError::Invalid(format!("Invalid {f}")),
            vtodo::ApplyError::TooLarge => TaskError::Limit,
        }
    }
}

/// The user's change applied to a server's newer copy, when the server
/// changed none of the fields the user changed (base: the copy the user
/// saw; fresh: the server's). `None`: both changed a field: a conflict.
pub fn three_way(base: &Todo, fresh: &Todo, patch: &Patch) -> Option<Patch> {
    let clash = |changed_by_server: bool, same_as_wanted: bool| changed_by_server && !same_as_wanted;
    if let Some(t) = &patch.title
        && clash(base.title != fresh.title, fresh.title == t.trim())
    {
        return None;
    }
    if let Some(n) = &patch.notes
        && clash(base.notes != fresh.notes, fresh.notes == n.trim())
    {
        return None;
    }
    if let Some(p) = patch.priority
        && clash(base.priority != fresh.priority, fresh.priority == p)
    {
        return None;
    }
    if let Some(c) = patch.completed
        && clash(base.completed != fresh.completed, fresh.completed == c)
    {
        return None;
    }
    if let Some(st) = &patch.status
        && clash(base.status != fresh.status, fresh.status.as_deref() == Some(st.as_str()))
    {
        return None;
    }
    if let Some(c) = &patch.column
        && clash(base.column != fresh.column, fresh.column == *c)
    {
        return None;
    }
    if patch.due.is_some() && base.due != fresh.due {
        return None;
    }
    if let Some(p) = &patch.parent_uid
        && clash(base.parent_uid != fresh.parent_uid, fresh.parent_uid == *p)
    {
        return None;
    }
    if let Some(c) = &patch.categories
        && clash(base.categories != fresh.categories, &fresh.categories == c)
    {
        return None;
    }
    if let Some(l) = &patch.links
        && clash(base.links != fresh.links, &fresh.links == l)
    {
        return None;
    }
    if patch.reminder_minutes.is_some() && (base.reminder_minutes != fresh.reminder_minutes || base.reminder_at != fresh.reminder_at) {
        return None;
    }
    Some(patch.clone())
}

fn internal(e: String) -> TaskError {
    TaskError::Internal(e)
}

async fn zone(pool: &db::pool::DbPoolManager, user: &str) -> chrono_tz::Tz {
    db::pool::with_user_db(pool, user, |c| Ok(vtodo::zone_or_utc(db::calendar::saved_time_zone(c).as_deref()))).await.unwrap_or(chrono_tz::UTC)
}

/// The services synced lists are written through (none in demo mode, or
/// when not set up).
pub struct Backends<'a> {
    pub caldav: Option<&'a crate::calendar::caldav_accounts::CalDavAccounts>,
    pub google: Option<google::GoogleTasks<'a>>,
}

impl Backends<'static> {
    pub fn global() -> Self {
        Backends {
            caldav: crate::calendar::caldav_accounts::global().map(|a| a.as_ref()),
            google: crate::calendar::google::global().map(|g| google::GoogleTasks::new(g)),
        }
    }
}

impl Backends<'_> {
    fn caldav(&self) -> Result<&crate::calendar::caldav_accounts::CalDavAccounts, TaskError> {
        self.caldav.ok_or(TaskError::Unavailable)
    }

    fn google(&self) -> Result<&google::GoogleTasks<'_>, TaskError> {
        self.google.as_ref().ok_or(TaskError::Unavailable)
    }
}

async fn view(pool: &db::pool::DbPoolManager, user: &str, id: String) -> Result<TaskView, TaskError> {
    db::pool::with_user_db(pool, user, move |c| store::task(c, &id)).await.map_err(internal)?.ok_or(TaskError::NotFound)
}

/// Store a task after a write: under `id` (Rave's own) or by its href (synced).
/// A task as written: where it is, its object, what was read from it, its sort key.
struct Kept {
    at: RemoteRef,
    raw: String,
    todo: Todo,
    position: String,
}

fn kept(at: RemoteRef, raw: String, todo: Todo, position: String) -> Kept {
    Kept { at, raw, todo, position }
}

async fn keep(pool: &db::pool::DbPoolManager, user: &str, list: i64, id: Option<String>, k: Kept) -> Result<String, TaskError> {
    let Kept { at, raw, todo, position } = k;
    db::pool::with_user_db(pool, user, move |c| match id {
        Some(id) => store::put_task(c, &id, list, &at, &raw, &todo, &position).map(|_| id),
        None => {
            let tx = store::write_tx(c)?;
            let id = store::put_remote(&tx, list, &at, &raw, &todo, &position)?;
            store::check_limits(&tx, list, "local", None)?;
            tx.commit().map_err(store::sql)?;
            Ok(id)
        }
    })
    .await
    .map_err(|e| if e == crate::calendar::http::codes::TOO_MANY_EVENTS { TaskError::Limit } else { TaskError::Internal(e) })
}

/// Write a new object into a list. Returns the task's Rave id.
/// `assignees`: on a shared board, who the new card is assigned to (in its
/// first event); ignored elsewhere.
async fn write_new(b: &Backends<'_>, pool: &db::pool::DbPoolManager, user: &str, list: &ListTarget, raw: String, z: chrono_tz::Tz, assignees: &[String]) -> Result<String, TaskError> {
    if !list.can_write {
        return Err(TaskError::ReadOnly);
    }
    if !list.enabled {
        return Err(TaskError::NotFound);
    }
    let todo = vtodo::parse(&raw, z).ok_or(TaskError::Invalid("unreadable".into()))?;
    match list.kind.as_str() {
        "local" => {
            let list_id = list.id;
            let n: i64 = db::pool::with_user_db(pool, user, move |c| c.query_row("SELECT COUNT(*) FROM tasks WHERE list_id = ?1", [list_id], |r| r.get(0)).map_err(store::sql))
                .await
                .map_err(internal)?;
            if n >= store::MAX_TASKS_PER_LIST {
                return Err(TaskError::Limit);
            }
            keep(pool, user, list.id, Some(uuid::Uuid::new_v4().to_string()), kept(RemoteRef::default(), raw, todo, String::new())).await
        }
        "caldav" => {
            let (at, stored) = b.caldav()?.put_new_task(user, list, &raw).await?;
            let todo = vtodo::parse(&stored, z).ok_or(TaskError::Invalid("unreadable".into()))?;
            keep(pool, user, list.id, None, kept(at, stored, todo, String::new())).await
        }
        "google" => {
            let account = list.source_id.ok_or(TaskError::NotFound)?;
            let remote = list.remote.clone().ok_or(TaskError::NotFound)?;
            let (at, stored, read, position) = b.google()?.create(pool, user, account, &remote, &todo).await?;
            keep(pool, user, list.id, None, kept(at, stored, read, position)).await
        }
        "matrix" => {
            let (patch, list_id, who) = (patch_of_todo(&todo), list.id, assignees.to_vec());
            let id = db::pool::with_user_db(pool, user, move |c| shared::create_card_for(c, list_id, &patch, None, &who)).await.map_err(internal)??;
            shared::wake(user);
            Ok(id)
        }
        _ => Err(TaskError::NotFound),
    }
}

/// A task's fields as a change that sets them all (a task copied to a
/// shared board).
fn patch_of_todo(t: &Todo) -> Patch {
    Patch {
        title: Some(t.title.clone()),
        notes: Some(t.notes.clone()),
        due: Some(t.due.as_ref().map(|d| vtodo::DueInput { value: d.value.clone(), all_day: d.all_day, zone: d.zone.clone() })),
        priority: Some(t.priority),
        status: t.status.clone().filter(|s| vtodo::STATUSES.contains(&s.as_str())).or_else(|| t.completed.then(|| "COMPLETED".to_string())),
        reminder_minutes: Some(t.reminder_minutes),
        mail: Some(t.mail.clone()),
        ..Patch::default()
    }
}

async fn list_target(pool: &db::pool::DbPoolManager, user: &str, list: i64) -> Result<ListTarget, TaskError> {
    db::pool::with_user_db(pool, user, move |c| store::list_target(c, list)).await.map_err(internal)?.ok_or(TaskError::NotFound)
}

/// Create a task in a list from the fields of `patch`, assigned to
/// `assignees` (as [`assign`] takes them; none: no one): on a shared board
/// in the card's first event, so no second change has to follow it to the
/// homeserver.
pub async fn create_assigned(pool: &db::pool::DbPoolManager, user: &str, list: i64, patch: &Patch, assignees: &[String]) -> Result<TaskView, TaskError> {
    let b = Backends::global();
    if assignees.is_empty() {
        return create_with(&b, pool, user, list, patch).await;
    }
    let target = list_target(pool, user, list).await?;
    let shared = target.kind == "matrix";
    let task = create_in(&b, pool, user, target, patch, assignees).await?;
    if shared {
        return Ok(task);
    }
    assign(pool, user, &task.id, assignees).await
}

pub async fn create_with(b: &Backends<'_>, pool: &db::pool::DbPoolManager, user: &str, list: i64, patch: &Patch) -> Result<TaskView, TaskError> {
    let target = list_target(pool, user, list).await?;
    create_in(b, pool, user, target, patch, &[]).await
}

async fn create_in(b: &Backends<'_>, pool: &db::pool::DbPoolManager, user: &str, target: ListTarget, patch: &Patch, assignees: &[String]) -> Result<TaskView, TaskError> {
    patch.check().map_err(|f| TaskError::Invalid(format!("Invalid {f}")))?;
    if target.kind == "google" && (patch.priority.is_some_and(|p| p != 0) || matches!(patch.reminder_minutes, Some(Some(_)))) {
        return Err(TaskError::Invalid("Google Tasks has no priority or reminders".into()));
    }
    let z = zone(pool, user).await;
    let raw = vtodo::new_object(&uuid::Uuid::new_v4().to_string(), patch, chrono::Utc::now())?;
    let id = write_new(b, pool, user, &target, raw, z, assignees).await?;
    pool.stats().bump(user, crate::internal_stats::Key::TasksCreated);
    view(pool, user, id).await
}

async fn stored(pool: &db::pool::DbPoolManager, user: &str, id: &str) -> Result<Stored, TaskError> {
    let id = id.to_string();
    db::pool::with_user_db(pool, user, move |c| store::stored(c, &id)).await.map_err(internal)?.ok_or(TaskError::NotFound)
}

/// Remove a task from Rave (after the server said it is gone).
async fn forget(pool: &db::pool::DbPoolManager, user: &str, id: &str) -> Result<(), TaskError> {
    let id = id.to_string();
    db::pool::with_user_db(pool, user, move |c| store::remove_task(c, &id).map(|_| ())).await.map_err(internal)
}

/// Change a task (only what `patch` names), wherever it is.
pub async fn update(pool: &db::pool::DbPoolManager, user: &str, id: &str, patch: &Patch) -> Result<TaskView, TaskError> {
    update_with(&Backends::global(), pool, user, id, patch).await
}

pub async fn update_with(b: &Backends<'_>, pool: &db::pool::DbPoolManager, user: &str, id: &str, patch: &Patch) -> Result<TaskView, TaskError> {
    let done = update_in(b, pool, user, id, patch).await;
    if done.is_ok() && (patch.completed == Some(true) || patch.status.as_deref() == Some("COMPLETED")) {
        pool.stats().bump(user, crate::internal_stats::Key::TasksCompleted);
    }
    done
}

async fn update_in(b: &Backends<'_>, pool: &db::pool::DbPoolManager, user: &str, id: &str, patch: &Patch) -> Result<TaskView, TaskError> {
    patch.check().map_err(|f| TaskError::Invalid(format!("Invalid {f}")))?;
    let s = stored(pool, user, id).await?;
    if !s.can_write {
        return Err(TaskError::ReadOnly);
    }
    if patch.is_empty() {
        return view(pool, user, s.id).await;
    }
    if s.kind == "matrix" {
        let (id, p) = (s.id.clone(), patch.clone());
        db::pool::with_user_db(pool, user, move |c| shared::update_card(c, &id, &p)).await.map_err(internal)??;
        shared::wake(user);
        return view(pool, user, s.id).await;
    }
    let z = zone(pool, user).await;
    let result = match s.kind.as_str() {
        "local" => {
            // Read, changed and written in one write transaction: a change
            // made meanwhile stays (and notes_append adds to the notes as
            // they are then).
            let (id, list, p) = (s.id.clone(), s.list_id, patch.clone());
            db::pool::with_user_db(pool, user, move |c| {
                let tx = store::write_tx(c)?;
                let Some(now) = store::stored(&tx, &id)? else { return Ok(Err(TaskError::NotFound)) };
                let raw = match vtodo::apply(&now.raw, &p, chrono::Utc::now()) {
                    Ok(raw) => raw,
                    Err(e) => return Ok(Err(e.into())),
                };
                let Some(todo) = vtodo::parse(&raw, z) else { return Ok(Err(TaskError::Invalid("unreadable".into()))) };
                store::put_task(&tx, &id, list, &RemoteRef::default(), &raw, &todo, "")?;
                tx.commit().map_err(store::sql)?;
                Ok(Ok(()))
            })
            .await
            .map_err(internal)?
        }
        "caldav" => match b.caldav()?.update_task(user, &s, patch, z).await {
            Ok((at, raw)) => {
                let todo = vtodo::parse(&raw, z).ok_or(TaskError::Invalid("unreadable".into()))?;
                keep(pool, user, s.list_id, None, kept(at, raw, todo, String::new())).await.map(|_| ())
            }
            Err(e) => Err(e),
        },
        "google" => {
            if patch.priority.is_some_and(|p| p != 0) || matches!(patch.reminder_minutes, Some(Some(_))) {
                return Err(TaskError::Invalid("Google Tasks has no priority or reminders".into()));
            }
            match b.google()?.update(pool, user, &s, patch).await {
                Ok((at, raw, todo, position)) => keep(pool, user, s.list_id, None, kept(at, raw, todo, position)).await.map(|_| ()),
                Err(e) => Err(e),
            }
        }
        _ => Err(TaskError::NotFound),
    };
    match result {
        Ok(()) => view(pool, user, s.id).await,
        Err(TaskError::Conflict { fresh: Some((at, raw)) }) => {
            // The server's copy is what the user sees next.
            if let Some(todo) = vtodo::parse(&raw, z) {
                keep(pool, user, s.list_id, None, kept(at, raw, todo, String::new())).await?;
            }
            Err(TaskError::Conflict { fresh: None })
        }
        Err(TaskError::Gone) => {
            forget(pool, user, &s.id).await?;
            Err(TaskError::Gone)
        }
        Err(e) => Err(e),
    }
}

/// Whether `want` can be a task's assignees in list `list_id`, checked
/// before a task is made with them: Matrix IDs (or "me") on a shared board,
/// only "me" elsewhere.
pub async fn check_assignees(pool: &db::pool::DbPoolManager, user: &str, list_id: i64, want: &[String]) -> Result<(), TaskError> {
    let want = want.to_vec();
    let room = db::pool::with_user_db(pool, user, move |c| shared::room(c, list_id)).await.map_err(internal)?;
    match room {
        Some(r) => shared::clean_assignees(&want, &r.user_id).map(|_| ()),
        None if want.iter().map(|w| w.trim()).filter(|w| !w.is_empty()).all(|w| w.eq_ignore_ascii_case(store::ME)) => Ok(()),
        None => Err(TaskError::Invalid("Only you (\"me\") can be assigned a task in a list that is not shared".into())),
    }
}

/// Assign a task: on a shared board to members of it (Matrix IDs, or "me"),
/// in any other list to the user ("me") or no one (kept in Rave, never sent
/// to a CalDAV or Google server). An empty `want` unassigns it.
pub async fn assign(pool: &db::pool::DbPoolManager, user: &str, id: &str, want: &[String]) -> Result<TaskView, TaskError> {
    let s = stored(pool, user, id).await?;
    if !s.can_write {
        return Err(TaskError::ReadOnly);
    }
    let (tid, want) = (s.id.clone(), want.to_vec());
    if s.kind == "matrix" {
        db::pool::with_user_db(pool, user, move |c| shared::assign_card(c, &tid, &want)).await.map_err(internal)??;
        shared::wake(user);
    } else {
        let mine = match want.iter().map(|w| w.trim()).filter(|w| !w.is_empty()).collect::<Vec<_>>()[..] {
            [] => false,
            ref all if all.iter().all(|w| w.eq_ignore_ascii_case(store::ME)) => true,
            _ => return Err(TaskError::Invalid("Only you (\"me\") can be assigned a task in a list that is not shared".into())),
        };
        db::pool::with_user_db(pool, user, move |c| store::set_mine(c, &tid, mine)).await.map_err(internal)?;
    }
    view(pool, user, s.id).await
}

/// Claim a task for the user: assigned to them only when no one has it yet
/// (or they have it already). One check-and-write at a time on this server
/// ([`shared::claim_lock`]). On a shared board another homeserver's claim
/// at the same time shows only at the echo: see [`shared::claim_settled`].
pub async fn claim(pool: &db::pool::DbPoolManager, user: &str, id: &str) -> Result<(shared::Claim, TaskView), TaskError> {
    let s = stored(pool, user, id).await?;
    if !s.can_write {
        return Err(TaskError::ReadOnly);
    }
    let (tid, kind) = (s.id.clone(), s.kind.clone());
    let got = db::pool::with_user_db(pool, user, move |c| {
        if kind == "matrix" {
            return shared::claim_card(c, &tid);
        }
        let _one = shared::claim_lock();
        let Some(t) = store::task(c, &tid)? else { return Ok(Err(TaskError::NotFound)) };
        if t.assigned_to_me {
            return Ok(Ok(shared::Claim::Already));
        }
        store::set_mine(c, &tid, true)?;
        Ok(Ok(shared::Claim::Claimed))
    })
    .await
    .map_err(internal)??;
    if got == shared::Claim::Claimed && s.kind == "matrix" {
        shared::wake(user);
    }
    Ok((got, view(pool, user, s.id).await?))
}

/// Delete a task (on its server too).
pub async fn delete(pool: &db::pool::DbPoolManager, user: &str, id: &str) -> Result<(), TaskError> {
    delete_with(&Backends::global(), pool, user, id).await
}

pub async fn delete_with(b: &Backends<'_>, pool: &db::pool::DbPoolManager, user: &str, id: &str) -> Result<(), TaskError> {
    let s = stored(pool, user, id).await?;
    if !s.can_write {
        return Err(TaskError::ReadOnly);
    }
    match s.kind.as_str() {
        "local" => {}
        "caldav" => match b.caldav()?.delete_task(user, &s).await {
            Ok(()) | Err(TaskError::Gone) => {}
            Err(e) => return Err(e),
        },
        "google" => match b.google()?.delete(pool, user, &s).await {
            Ok(()) | Err(TaskError::Gone) => {}
            Err(e) => return Err(e),
        },
        "matrix" => {
            let id = s.id.clone();
            db::pool::with_user_db(pool, user, move |c| shared::delete_card(c, &id)).await.map_err(internal)??;
            shared::wake(user);
            return Ok(());
        }
        _ => return Err(TaskError::NotFound),
    }
    forget(pool, user, &s.id).await
}

/// Move a task to another list (with the change in `patch`): written there
/// first, then removed where it was; when that fails, the new copy is
/// removed again. Returns the task in its new list (a new Rave id).
pub async fn move_to(pool: &db::pool::DbPoolManager, user: &str, id: &str, to: i64, patch: &Patch) -> Result<TaskView, TaskError> {
    move_with(&Backends::global(), pool, user, id, to, patch).await
}

pub async fn move_with(b: &Backends<'_>, pool: &db::pool::DbPoolManager, user: &str, id: &str, to: i64, patch: &Patch) -> Result<TaskView, TaskError> {
    patch.check().map_err(|f| TaskError::Invalid(format!("Invalid {f}")))?;
    let s = stored(pool, user, id).await?;
    if s.list_id == to {
        return update_with(b, pool, user, id, patch).await;
    }
    if !s.can_write {
        return Err(TaskError::ReadOnly);
    }
    let target = list_target(pool, user, to).await?;
    let z = zone(pool, user).await;
    // The parent link and links to other cards stay behind (they are in
    // the other list).
    let mut p = patch.clone();
    p.parent_uid = Some(None);
    p.links = Some(Vec::new());
    if target.kind == "google" {
        p.priority = Some(0);
        p.reminder_minutes = Some(None);
    }
    let raw = vtodo::apply(&s.raw, &p, chrono::Utc::now())?;
    let new_id = write_new(b, pool, user, &target, raw, z, &[]).await?;
    // Rave's own comments go along (removing the old task would take them).
    let (from, to_id) = (s.id.clone(), new_id.clone());
    db::pool::with_user_db(pool, user, move |c| comments::move_local(c, &from, &to_id)).await.map_err(internal)?;
    if let Err(e) = delete_with(b, pool, user, &s.id).await {
        let (from, to_id) = (new_id.clone(), s.id.clone());
        let _ = db::pool::with_user_db(pool, user, move |c| comments::move_local(c, &from, &to_id)).await;
        let _ = delete_with(b, pool, user, &new_id).await;
        return Err(e);
    }
    view(pool, user, new_id).await
}

/// Where the mail a task was made from is now: by its Message-ID (it may
/// have moved since), else the folder and UID it was in.
pub fn find_mail(conn: &rusqlite::Connection, task: &TaskView) -> Result<Option<(String, u32)>, String> {
    let Some(m) = &task.mail else { return Ok(None) };
    if let (Some(folder), Some(uid)) = (&m.folder, m.uid) {
        let there = db::messages::get_single_message(conn, folder, uid)?;
        let same = there.as_ref().is_some_and(|msg| m.message_id.is_none() || msg.message_id.as_deref().map(str::trim) == m.message_id.as_deref().map(str::trim));
        if same {
            return Ok(Some((folder.clone(), uid)));
        }
    }
    match &m.message_id {
        Some(id) if !id.is_empty() => db::messages::find_by_message_id(conn, id),
        _ => Ok(None),
    }
}

#[cfg(test)]
#[path = "tests.rs"]
mod tests;
