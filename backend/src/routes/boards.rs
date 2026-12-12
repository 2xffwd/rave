//! Shared task boards (feature `matrix`; [`crate::tasks::shared`],
//! [`crate::matrix::boards`], docs/tasks.md "Shared boards"). Below
//! `/api/tasks`:
//!
//! - `POST /boards` `{name, account?, people?, columns_from?}` → 201 `{list}`:
//!   a new board room on the account (main by default), with the people
//!   (Matrix IDs) invited and the columns of list `columns_from` (else the
//!   default columns). The main account of an internal homeserver reaches
//!   only people of this server (422 `CHAT_ADDRESS_REMOTE`).
//! - `POST /lists/{id}/share` `{name?, account?, people?, include_done?}` →
//!   201 `{list, copied}`: an existing list as a new board room. A list of
//!   Rave's own becomes the board (the same id; done tasks left out move to
//!   a list of their own); a CalDAV or Google list is copied (`copied`). The
//!   cards go out through the outbox; `list.shared.sharing` tells how far.
//!   Refused up front past a board's limits: 422 `BOARD_TOO_MANY` (detail:
//!   how many) or `BOARD_TOO_LONG` (detail: how many; the message names the
//!   first). A list of Rave's own whose tasks hold what a card cannot
//!   (subtask links, repeat rules, due dates a card cannot carry) is shared
//!   only with `accept_loss: true`; else 422 `BOARD_SHARE_LOSS`, detail what
//!   would be lost and how many: `subtasks:2,repeating:1,due:1`.
//! - `GET /boards/invites` → `{invites: [{room, name, inviter, inviter_name,
//!   account, homeserver}]}`; `POST /boards/invites/{room}/join` → `{list}`;
//!   `POST /boards/invites/{room}/decline`. Chat's join by address
//!   (`routes/chat_new.rs`) opens a board room the same way.
//! - `GET /lists/{id}/members` → `{members: [{user_id, name, membership
//!   (join | invite), level, role, me}], can_invite, can_remove,
//!   can_set_roles}`; `POST /lists/{id}/members` `{user}` invites;
//!   `PUT /lists/{id}/members/{user}` `{role: owner | manager | member |
//!   viewer}`; `DELETE /lists/{id}/members/{user}` removes them (or takes the
//!   invite back).
//! - `PUT /lists/{id}/sharing` `{notices}`: change notices to the room on
//!   or off (managers).
//! - `POST /lists/{id}/leave` `{mode?: "close"}` → `{kept}`: leaves the room;
//!   the cards carry on as a list of Rave's own (`kept`, its id, or null).
//!   The last owner of a board others are on gets 409 `BOARD_LAST_OWNER`
//!   unless `mode` is `leave` (the board goes on without an owner) or
//!   `close` (everyone else is removed first).
//!
//! The demo refuses all of these (they are not among its writes).

use std::sync::Arc;

use axum::extract::Path;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::{Extension, Json};
use matrix_sdk::ruma::{OwnedUserId, RoomId, UserId};
use matrix_sdk::{Room, RoomMemberships, RoomState};
use serde::Deserialize;
use serde_json::{json, Map, Value};

use crate::auth::session::SessionState;
use crate::db;
use crate::error::AppError;
use crate::matrix::{self, boards, Account, UserClient};
use crate::tasks::board::Board;
use crate::tasks::shared::{self, BoardRoom};
use crate::tasks::store;

use super::chat::account_client;
use super::chat_new::remote_for_internal;

pub const LAST_OWNER: &str = "BOARD_LAST_OWNER";
pub const NOT_ALLOWED: &str = "BOARD_NOT_ALLOWED";
pub const LIMIT: &str = "BOARD_LIMIT";
pub const FAILED: &str = "BOARD_FAILED";
pub const TOO_MANY: &str = "BOARD_TOO_MANY";
pub const TOO_LONG: &str = "BOARD_TOO_LONG";
pub const SHARE_LOSS: &str = "BOARD_SHARE_LOSS";
const REMOTE: &str = "CHAT_ADDRESS_REMOTE";
/// People invited with a new board at most.
const MAX_PEOPLE: usize = 50;

fn refused(status: StatusCode, code: &'static str, message: &str) -> AppError {
    AppError::Status { status, code, message: message.to_string() }
}

fn db_err(e: String) -> AppError {
    AppError::InternalError(format!("Database error: {e}"))
}

/// A board's state not read into a new list: over the board limit (another
/// board joined meanwhile) is the limit's refusal, not a server error.
fn state_error(e: String) -> AppError {
    if e == boards::OVER_LIMIT {
        refused(StatusCode::FORBIDDEN, LIMIT, "You are on as many shared boards as Rave allows")
    } else {
        AppError::InternalError(e)
    }
}

fn failed(e: impl std::fmt::Display) -> AppError {
    refused(StatusCode::BAD_GATEWAY, FAILED, &format!("The chat server refused this: {e}"))
}

/// A person on another server, from the main account of an internal homeserver.
fn unreachable(c: &UserClient, who: &UserId) -> bool {
    let internal = matrix::global().is_some_and(|m| m.internal().is_some());
    c.account == Account::Main && remote_for_internal(internal, c.client.user_id().map(|u| u.server_name().as_str()), Some(who.server_name().as_str()))
}

fn person(c: &UserClient, s: &str) -> Result<OwnedUserId, AppError> {
    let uid = UserId::parse(s.trim()).map_err(|_| AppError::BadRequest("bad user id".to_string()))?;
    if unreachable(c, &uid) {
        return Err(refused(StatusCode::UNPROCESSABLE_ENTITY, REMOTE, "This server's chat does not reach other Matrix servers"));
    }
    Ok(uid)
}

/// The people a new board's room invites (checked, without the user).
fn invitees(c: &UserClient, people: &[String]) -> Result<Vec<OwnedUserId>, AppError> {
    if people.len() > MAX_PEOPLE {
        return Err(AppError::BadRequest("at most 50 people".to_string()));
    }
    let mut invite: Vec<OwnedUserId> = Vec::new();
    for p in people {
        let uid = person(c, p)?;
        if !c.meta.is_own(uid.as_str()) && !invite.contains(&uid) {
            invite.push(uid);
        }
    }
    Ok(invite)
}

async fn list_json(pool: &db::pool::DbPoolManager, user: &str, list: i64) -> Result<Value, AppError> {
    let l = db::pool::with_user_db(pool, user, move |c| store::list(c, list)).await.map_err(db_err)?;
    Ok(json!(l))
}

#[derive(Deserialize)]
pub struct CreateBody {
    pub name: String,
    #[serde(default)]
    pub account: Option<Account>,
    #[serde(default)]
    pub people: Vec<String>,
    #[serde(default)]
    pub columns_from: Option<i64>,
}

/// `POST /api/tasks/boards`: a new shared board.
pub async fn create(
    Extension(session): Extension<SessionState>,
    Extension(pool): Extension<Arc<db::pool::DbPoolManager>>,
    Json(b): Json<CreateBody>,
) -> Result<Response, AppError> {
    let user = session.user_hash.clone();
    let name = store::clean_list_name(&b.name).ok_or_else(|| AppError::BadRequest("Invalid name".to_string()))?;
    let c = account_client(&user, b.account.unwrap_or_default()).await?;
    let invite = invitees(&c, &b.people)?;
    let from = b.columns_from;
    let (count, layout) = db::pool::with_user_db(&pool, &user, move |conn| {
        let layout = match from {
            Some(id) => crate::tasks::board::stored_layout(conn, id)?.map(|s| Board::read(s.as_deref())),
            None => None,
        };
        Ok((shared::count(conn)?, layout))
    })
    .await
    .map_err(db_err)?;
    if count >= shared::MAX_SHARED_BOARDS {
        return Err(refused(StatusCode::FORBIDDEN, LIMIT, "You are on as many shared boards as Rave allows"));
    }
    let board = shared::initial_board(&name, layout.as_ref());
    let room = boards::create_room(&c.client, &name, board, invite).await.map_err(failed)?;
    let list = boards::read_state(&c.client, &room, &pool, &user, c.account).await.map_err(state_error)?;
    boards::wake(&user);
    Ok((StatusCode::CREATED, Json(json!({ "list": list_json(&pool, &user, list).await? }))).into_response())
}

#[derive(Deserialize)]
pub struct ShareBody {
    /// The board's name (default: the list's).
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub account: Option<Account>,
    #[serde(default)]
    pub people: Vec<String>,
    /// Done tasks go along as archived cards.
    #[serde(default)]
    pub include_done: bool,
    /// Share even though subtask links, repeat rules or due dates are lost.
    #[serde(default)]
    pub accept_loss: bool,
}

fn share_refused(e: shared::ShareRefused) -> AppError {
    use shared::ShareRefused as R;
    match e {
        R::NotFound => AppError::NotFound("No such list".to_string()),
        R::NotShareable => refused(StatusCode::CONFLICT, NOT_ALLOWED, "This list cannot be shared"),
        R::Boards => refused(StatusCode::FORBIDDEN, LIMIT, "You are on as many shared boards as Rave allows"),
        R::TooMany(n) => AppError::Status {
            status: StatusCode::UNPROCESSABLE_ENTITY,
            code: TOO_MANY,
            message: format!("The list has {n} tasks to share; a shared board holds at most {}", shared::MAX_LIVE_CARDS),
        }
        .with_code(TOO_MANY)
        .with_detail(n.to_string()),
        R::TooLong(n, first) => AppError::Status {
            status: StatusCode::UNPROCESSABLE_ENTITY,
            code: TOO_LONG,
            message: format!(
                "{n} tasks are too long for a shared board (titles up to {} characters, notes up to {}), the first: {}",
                shared::MAX_TITLE_CHARS,
                shared::MAX_NOTES_CHARS,
                crate::calendar::ics::clip_chars(&first, 80)
            ),
        }
        .with_code(TOO_LONG)
        .with_detail(n.to_string()),
    }
}

/// `POST /api/tasks/lists/{id}/share`: share an existing list as a board.
pub async fn share(
    Extension(session): Extension<SessionState>,
    Extension(pool): Extension<Arc<db::pool::DbPoolManager>>,
    Path(list): Path<i64>,
    Json(b): Json<ShareBody>,
) -> Result<Response, AppError> {
    let user = session.user_hash.clone();
    let include_done = b.include_done;
    // What the tasks would lose as cards: asked about before anything else.
    if !b.accept_loss {
        let loss = db::pool::with_user_db(&pool, &user, move |conn| match shared::share_plan(conn, list, include_done, "")? {
            Ok((_, cards)) => shared::share_loss(conn, list, &cards),
            Err(_) => Ok(shared::ShareLoss::default()),
        })
        .await
        .map_err(db_err)?;
        if !loss.is_empty() {
            return Err(AppError::Status {
                status: StatusCode::UNPROCESSABLE_ENTITY,
                code: SHARE_LOSS,
                message: "Some tasks hold what a card cannot (subtask links, repeat rules, due dates): share with accept_loss to go on without them".to_string(),
            }
            .with_code(SHARE_LOSS)
            .with_detail(loss.detail()));
        }
    }
    let c = account_client(&user, b.account.unwrap_or_default()).await?;
    let invite = invitees(&c, &b.people)?;
    let me = c.client.user_id().map(|u| u.to_string()).unwrap_or_default();
    let asked = b.name.clone();
    let me2 = me.clone();
    // Checked before the room is made: the list, its size, the boards limit.
    let (plan, kind, name, count) = db::pool::with_user_db(&pool, &user, move |conn| {
        let plan = shared::share_plan(conn, list, include_done, &me2)?;
        let kind = store::list_kind(conn, list)?.unwrap_or_default();
        let own = store::list(conn, list)?.map(|l| l.name).unwrap_or_default();
        let name = asked.as_deref().and_then(store::clean_list_name).or_else(|| store::clean_list_name(&own)).unwrap_or_else(|| "Board".to_string());
        Ok((plan, kind, name, shared::count(conn)?))
    })
    .await
    .map_err(db_err)?;
    let (layout, _) = plan.map_err(share_refused)?;
    if count >= shared::MAX_SHARED_BOARDS {
        return Err(share_refused(shared::ShareRefused::Boards));
    }
    let board = shared::initial_board(&name, Some(&layout));
    let room = boards::create_room(&c.client, &name, board.clone(), invite).await.map_err(failed)?;
    let (acc, rid) = (c.account.as_str(), room.room_id().to_string());
    let n2 = name.clone();
    let shared_list = db::pool::with_user_db(&pool, &user, move |conn| shared::share_list(conn, list, include_done, (acc, &rid, &me), &n2, &board)).await.map_err(db_err)?;
    let id = match shared_list {
        Ok(id) => id,
        Err(e) => {
            // The list changed meanwhile: the empty room goes again.
            if let Err(err) = room.leave().await {
                tracing::info!(error = %err, "Boards: an unused board room not left");
            }
            return Err(share_refused(e));
        }
    };
    if let Err(e) = boards::read_state(&c.client, &room, &pool, &user, c.account).await {
        // The worker reads it later; the cards are queued already.
        tracing::info!(error = %e, "Boards: a shared list's room not read yet");
    }
    boards::wake(&user);
    Ok((StatusCode::CREATED, Json(json!({ "list": list_json(&pool, &user, id).await?, "copied": kind != "local" }))).into_response())
}

/// `GET /api/tasks/boards/invites`: board invites on all the user's accounts.
pub async fn invites(Extension(session): Extension<SessionState>) -> Result<Response, AppError> {
    let Some(m) = matrix::global() else { return Ok(Json(json!({ "invites": [] })).into_response()) };
    let mut out = Vec::new();
    for c in m.all(&session.user_hash).await {
        for room in c.client.invited_rooms().into_iter().filter(boards::is_board) {
            let details = room.invite_details().await.ok();
            let inviter = details.as_ref().and_then(|d| d.inviter.as_ref());
            out.push(json!({
                "room": room.room_id().as_str(),
                "name": room.name(),
                "inviter": inviter.map(|m| m.user_id().to_string()),
                "inviter_name": inviter.and_then(|m| m.display_name().map(str::to_string)),
                "account": c.account,
                "homeserver": c.client.user_id().map(|u| u.server_name().to_string()),
            }));
        }
    }
    Ok(Json(json!({ "invites": out })).into_response())
}

/// The invited board room `id` among the user's accounts.
async fn invited(user: &str, id: &str) -> Result<(Arc<UserClient>, Room), AppError> {
    let rid = RoomId::parse(id).map_err(|_| AppError::BadRequest("bad room id".to_string()))?;
    let m = matrix::global().ok_or_else(|| AppError::ServiceUnavailable("Chat is not set up".to_string()))?;
    for c in m.all(user).await {
        if let Some(room) = c.client.get_room(&rid).filter(|r| r.state() == RoomState::Invited && boards::is_board(r)) {
            return Ok((c, room));
        }
    }
    Err(AppError::NotFound("No such board invite".to_string()))
}

/// `POST /api/tasks/boards/invites/{room}/join`.
pub async fn join(
    Extension(session): Extension<SessionState>,
    Extension(pool): Extension<Arc<db::pool::DbPoolManager>>,
    Path(id): Path<String>,
) -> Result<Response, AppError> {
    let user = session.user_hash.clone();
    let (c, room) = invited(&user, &id).await?;
    let list = open_board(&pool, &user, &c, room, true).await?;
    boards::wake(&user);
    Ok(Json(json!({ "list": list })).into_response())
}

/// A board room on `c` as a list under Tasks (also from Chat's join by
/// address): joined first when `join` (an invite; or a room joined in another
/// client that is still an invite here, which joining settles), and its list
/// made, with the whole state read, when Rave has none yet. The list (JSON).
pub(super) async fn open_board(pool: &db::pool::DbPoolManager, user: &str, c: &UserClient, room: Room, join: bool) -> Result<Value, AppError> {
    let (account, rid) = (c.account.as_str(), room.room_id().to_string());
    let known = db::pool::with_user_db(pool, user, move |conn| shared::list_for_room(conn, account, &rid)).await.map_err(db_err)?;
    if known.is_none() {
        let count = db::pool::with_user_db(pool, user, shared::count).await.map_err(db_err)?;
        if count >= shared::MAX_SHARED_BOARDS {
            return Err(refused(StatusCode::FORBIDDEN, LIMIT, "You are on as many shared boards as Rave allows"));
        }
    }
    if join {
        room.join().await.map_err(failed)?;
    }
    let list = match known {
        Some(list) => list,
        None => {
            let room = c.client.get_room(room.room_id()).unwrap_or(room);
            boards::read_state(&c.client, &room, pool, user, c.account).await.map_err(state_error)?
        }
    };
    // The worker subscribes to the room (and finds any other board joined
    // elsewhere) now rather than at its next sweep.
    boards::rooms_changed(user);
    list_json(pool, user, list).await
}

/// `POST /api/tasks/boards/invites/{room}/decline`.
pub async fn decline(Extension(session): Extension<SessionState>, Path(id): Path<String>) -> Result<Response, AppError> {
    let (_, room) = invited(&session.user_hash, &id).await?;
    room.leave().await.map_err(failed)?;
    Ok(Json(json!({ "status": "ok" })).into_response())
}

/// A shared board's room, its client, and what Rave holds of it.
async fn board(pool: &db::pool::DbPoolManager, user: &str, list: i64) -> Result<(Arc<UserClient>, Room, BoardRoom), AppError> {
    let r = db::pool::with_user_db(pool, user, move |c| shared::room(c, list)).await.map_err(db_err)?.ok_or_else(|| AppError::NotFound("No such shared board".to_string()))?;
    let account = if r.account == "external" { Account::External } else { Account::Main };
    let c = account_client(user, account).await?;
    let rid = RoomId::parse(&r.room_id).map_err(|_| AppError::NotFound("No such shared board".to_string()))?;
    let room = c.client.get_room(&rid).filter(|r| r.state() == RoomState::Joined).ok_or_else(|| AppError::NotFound("Not on this board".to_string()))?;
    Ok((c, room, r))
}

/// The room's members as the server has them now (the SDK's list can miss
/// a leave that the sliding sync did not bring).
async fn members_now(room: &Room, which: RoomMemberships) -> Result<Vec<matrix_sdk::room::RoomMember>, AppError> {
    room.mark_members_missing();
    room.members(which).await.map_err(failed)
}

fn not_allowed() -> AppError {
    refused(StatusCode::FORBIDDEN, NOT_ALLOWED, "Your role on this board does not allow this")
}

/// `GET /api/tasks/lists/{id}/members`.
pub async fn members(
    Extension(session): Extension<SessionState>,
    Extension(pool): Extension<Arc<db::pool::DbPoolManager>>,
    Path(list): Path<i64>,
) -> Result<Response, AppError> {
    let (c, room, _) = board(&pool, &session.user_hash, list).await?;
    let (levels, _) = boards::levels(&room).await.unwrap_or_default();
    let people = members_now(&room, RoomMemberships::JOIN | RoomMemberships::INVITE).await?;
    let mut out: Vec<Value> = people
        .iter()
        .map(|m| {
            let level = match m.power_level() {
                matrix_sdk::ruma::events::room::power_levels::UserPowerLevel::Int(i) => i.into(),
                _ => i64::MAX,
            };
            json!({
                "user_id": m.user_id().as_str(),
                "name": m.display_name(),
                "membership": m.membership().as_str(),
                "level": level.min(i64::from(u32::MAX)),
                "role": shared::role(level, &levels),
                "me": c.client.user_id() == Some(m.user_id()),
            })
        })
        .collect();
    out.sort_by_key(|v| (v["membership"] != "join", std::cmp::Reverse(v["level"].as_i64().unwrap_or(0)), v["name"].as_str().unwrap_or("").to_lowercase()));
    Ok(Json(json!({
        "members": out,
        "can_invite": levels.me >= levels.invite,
        "can_remove": levels.me >= levels.kick,
        "can_set_roles": levels.me >= levels.roles,
        "account": c.account,
    }))
    .into_response())
}

#[derive(Deserialize)]
pub struct InviteBody {
    pub user: String,
}

/// `POST /api/tasks/lists/{id}/members`: invite someone.
pub async fn invite(
    Extension(session): Extension<SessionState>,
    Extension(pool): Extension<Arc<db::pool::DbPoolManager>>,
    Path(list): Path<i64>,
    Json(b): Json<InviteBody>,
) -> Result<Response, AppError> {
    let (c, room, r) = board(&pool, &session.user_hash, list).await?;
    if r.levels.me < r.levels.invite {
        return Err(not_allowed());
    }
    let uid = person(&c, &b.user)?;
    room.invite_user_by_id(&uid).await.map_err(failed)?;
    Ok(Json(json!({ "status": "ok" })).into_response())
}

#[derive(Deserialize)]
pub struct RoleBody {
    pub role: String,
}

/// `PUT /api/tasks/lists/{id}/members/{user}`: give someone a role.
pub async fn set_role(
    Extension(session): Extension<SessionState>,
    Extension(pool): Extension<Arc<db::pool::DbPoolManager>>,
    Path((list, who)): Path<(i64, String)>,
    Json(b): Json<RoleBody>,
) -> Result<Response, AppError> {
    let (c, room, r) = board(&pool, &session.user_hash, list).await?;
    if r.levels.me < r.levels.roles {
        return Err(not_allowed());
    }
    let uid = UserId::parse(who.trim()).map_err(|_| AppError::BadRequest("bad user id".to_string()))?;
    let current = boards::power_levels_content(&c.client, &room).await.map_err(failed)?;
    let next = shared::with_role(&current, uid.as_str(), &b.role).ok_or_else(|| AppError::BadRequest("Invalid role".to_string()))?;
    room.send_state_event_raw("m.room.power_levels", "", next).await.map_err(failed)?;
    Ok(Json(json!({ "status": "ok" })).into_response())
}

/// `DELETE /api/tasks/lists/{id}/members/{user}`: remove someone (or take
/// their invite back).
pub async fn remove(
    Extension(session): Extension<SessionState>,
    Extension(pool): Extension<Arc<db::pool::DbPoolManager>>,
    Path((list, who)): Path<(i64, String)>,
) -> Result<Response, AppError> {
    let (c, room, r) = board(&pool, &session.user_hash, list).await?;
    let uid = UserId::parse(who.trim()).map_err(|_| AppError::BadRequest("bad user id".to_string()))?;
    if c.client.user_id() == Some(&*uid) {
        return Err(AppError::BadRequest("Leave the board instead".to_string()));
    }
    if r.levels.me < r.levels.kick {
        return Err(not_allowed());
    }
    room.kick_user(&uid, None).await.map_err(failed)?;
    Ok(Json(json!({ "status": "ok" })).into_response())
}

#[derive(Deserialize)]
pub struct SharingBody {
    pub notices: Option<bool>,
}

/// `PUT /api/tasks/lists/{id}/sharing`: the board's settings.
pub async fn sharing(
    Extension(session): Extension<SessionState>,
    Extension(pool): Extension<Arc<db::pool::DbPoolManager>>,
    Path(list): Path<i64>,
    Json(b): Json<SharingBody>,
) -> Result<Response, AppError> {
    let user = session.user_hash.clone();
    let mut patch = Map::new();
    if let Some(on) = b.notices {
        patch.insert("notices".into(), json!(if on { "changes" } else { "off" }));
    }
    if patch.is_empty() {
        return Err(AppError::BadRequest("nothing to change".to_string()));
    }
    db::pool::with_user_db(&pool, &user, move |c| shared::set_board_fields(c, list, patch))
        .await
        .map_err(db_err)?
        .map_err(super::tasks::task_error)?;
    boards::wake(&user);
    Ok(Json(json!({ "list": list_json(&pool, &user, list).await? })).into_response())
}

#[derive(Deserialize, Default)]
pub struct LeaveBody {
    /// `leave`: even as the last owner; `close`: remove everyone first.
    #[serde(default)]
    pub mode: Option<String>,
}

/// `POST /api/tasks/lists/{id}/leave`.
pub async fn leave(
    Extension(session): Extension<SessionState>,
    Extension(pool): Extension<Arc<db::pool::DbPoolManager>>,
    Path(list): Path<i64>,
    Json(b): Json<LeaveBody>,
) -> Result<Response, AppError> {
    let user = session.user_hash.clone();
    let mode = b.mode;
    let (c, room, r) = board(&pool, &user, list).await?;
    let me = c.client.user_id().map(|u| u.to_owned());
    let joined = members_now(&room, RoomMemberships::JOIN).await?;
    let others: Vec<OwnedUserId> = joined.iter().map(|m| m.user_id().to_owned()).filter(|u| Some(u) != me.as_ref()).collect();
    let owner_left = joined.iter().any(|m| Some(m.user_id()) != me.as_deref() && {
        match m.power_level() {
            matrix_sdk::ruma::events::room::power_levels::UserPowerLevel::Int(i) => i64::from(i) >= r.levels.roles,
            _ => true,
        }
    });
    let i_own = r.levels.me >= r.levels.roles;
    match mode.as_deref() {
        Some("close") => {
            if r.levels.me < r.levels.kick {
                return Err(not_allowed());
            }
            for u in &others {
                if let Err(e) = room.kick_user(u, Some("The board was closed")).await {
                    tracing::info!(error = %e, "Boards: a member not removed at closing");
                }
            }
        }
        Some("leave") => {}
        None if i_own && !owner_left && !others.is_empty() => {
            return Err(refused(StatusCode::CONFLICT, LAST_OWNER, "You are the board's last owner"));
        }
        None => {}
        Some(_) => return Err(AppError::BadRequest("Invalid mode".to_string())),
    }
    room.leave().await.map_err(failed)?;
    let kept = db::pool::with_user_db(&pool, &user, move |c| shared::detach(c, list)).await.map_err(db_err)?;
    Ok(Json(json!({ "kept": kept })).into_response())
}
