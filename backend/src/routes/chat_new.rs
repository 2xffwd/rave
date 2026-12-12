//! Starting chats (feature `matrix`): joining a room by its address, and new
//! chats with people, on Matrix or through one of the user's network logins.
//!
//! Matrix:
//! - `POST /api/chat/address` `{address, account?}` → a preview of the room
//!   (`#room:server`, `!id:server`, a matrix.to link or a `matrix:` URI)
//!   with `action`: what to offer (open, accept, join; a shared task board
//!   opens under Tasks); `POST /api/chat/address/join` the same → `{room,
//!   joined}` (a board: also `{board, list}`).
//! - `POST /api/chat/people` `{account?, query}` → `{people}` from the
//!   homeserver's user directory (a full Matrix ID is always offered).
//! - `POST /api/chat/new` `{account?, people, name?}` → `{room, created,
//!   joined}`: the one-to-one chat with one person (an existing one when there
//!   is one), else a new private group with everyone invited.
//!
//! Networks (bridges of this server, the main account only):
//! - `GET /api/chat/bridges/{id}/capabilities` → what the network offers:
//!   `{search, contacts, lookup: {phone, email, username}, dm, group}`.
//! - `POST /api/chat/bridges/{id}/people` `{login_id?, query}` → `{people,
//!   source}`: the network's search, else the login's contacts filtered here,
//!   and a phone number, address or user name looked up.
//! - `POST /api/chat/bridges/{id}/chats` `{login_id?, people, name?}` →
//!   `{room, created, joined, failed}`: the one-to-one chat (existing or made
//!   by the bridge), else a group the bridge creates on the network.
//!
//! The internal homeserver is not federated: an address or person on another
//! server needs the user's own Matrix account (422 `CHAT_ADDRESS_REMOTE`).
//! The demo refuses all of it (writes, and reads under `chat/bridges`).

use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use axum::extract::Path;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::{Extension, Json};
use matrix_sdk::ruma::api::client::room::create_room;
use matrix_sdk::ruma::api::client::state::get_state_event_for_key;
use matrix_sdk::ruma::api::error::ErrorKind;
use matrix_sdk::ruma::events::room::encryption::RoomEncryptionEventContent;
use matrix_sdk::ruma::events::{InitialStateEvent, StateEventType};
use matrix_sdk::ruma::matrix_uri::MatrixId;
use matrix_sdk::ruma::room::RoomType;
use matrix_sdk::ruma::{MatrixToUri, MatrixUri, OwnedRoomId, OwnedRoomOrAliasId, OwnedServerName, OwnedUserId, RoomAliasId, RoomId, RoomOrAliasId, UserId};
use matrix_sdk::RoomState;
use serde::Deserialize;
use serde_json::{json, Value};

use crate::auth::session::SessionState;
use crate::db;
use crate::error::AppError;
use crate::matrix::bridges::{LoginError, Provisioner};
use crate::matrix::{self, boards, Account, UserClient};
use crate::tasks::shared;

use super::chat::{account_client, client, login_error};
use super::chat_direct::{dm_lock, existing, remember_dm, wait_joined};

const CHAT_ADDRESS_INVALID: &str = "CHAT_ADDRESS_INVALID";
const CHAT_ADDRESS_PERSON: &str = "CHAT_ADDRESS_PERSON";
const CHAT_ADDRESS_NOT_FOUND: &str = "CHAT_ADDRESS_NOT_FOUND";
const CHAT_ADDRESS_REMOTE: &str = "CHAT_ADDRESS_REMOTE";
const CHAT_JOIN_FORBIDDEN: &str = "CHAT_JOIN_FORBIDDEN";
const CHAT_JOIN_FAILED: &str = "CHAT_JOIN_FAILED";
const CHAT_NEW_FAILED: &str = "CHAT_NEW_FAILED";
const CHAT_NEW_OWN: &str = "CHAT_NEW_OWN";
const CHAT_DM_UNSUPPORTED: &str = "CHAT_DM_UNSUPPORTED";
const CHAT_GROUP_UNSUPPORTED: &str = "CHAT_GROUP_UNSUPPORTED";
const CHAT_GROUP_NAME_REQUIRED: &str = "CHAT_GROUP_NAME_REQUIRED";
const CHAT_GROUP_SIZE: &str = "CHAT_GROUP_SIZE";
const CHAT_NO_LOGIN: &str = "CHAT_NO_LOGIN";

/// Longest address, search or group name taken.
const MAX_TEXT: usize = 255;
/// Most people in one new chat.
const MAX_PEOPLE: usize = 50;
/// Most people in one answer.
const MAX_RESULTS: usize = 50;
/// How long a login's contact list is kept for searching it again.
const CONTACTS_TTL: Duration = Duration::from_secs(300);
/// Contact lists kept at most (users × logins).
const CONTACTS_KEPT: usize = 64;

fn refused(status: StatusCode, code: &'static str, message: impl Into<String>) -> AppError {
    AppError::Status { status, code, message: message.into() }
}

fn too_long(s: &str) -> Result<(), AppError> {
    if s.len() > MAX_TEXT {
        return Err(AppError::BadRequest("too long".to_string()));
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// Addresses

/// Why an address cannot be joined as typed.
#[derive(Debug, PartialEq, Eq)]
pub enum AddressError {
    /// Not a room address at all.
    Invalid,
    /// A person (`@name:server`): a new chat, not a room to join.
    Person,
}

/// A room address as typed or pasted: `#room:server`, `!id:server`, a
/// matrix.to link or a `matrix:` URI (with their `via` servers), or
/// `room:server` without the `#`.
pub fn parse_address(input: &str) -> Result<(OwnedRoomOrAliasId, Vec<OwnedServerName>), AddressError> {
    let s = input.trim();
    if s.is_empty() || s.len() > MAX_TEXT {
        return Err(AddressError::Invalid);
    }
    let from_id = |id: &MatrixId, via: &[OwnedServerName]| match id {
        MatrixId::Room(r) => Ok((OwnedRoomOrAliasId::from(r.clone()), via.to_vec())),
        MatrixId::RoomAlias(a) => Ok((OwnedRoomOrAliasId::from(a.clone()), via.to_vec())),
        MatrixId::Event(r, _) => Ok((r.clone(), via.to_vec())),
        MatrixId::User(_) => Err(AddressError::Person),
        _ => Err(AddressError::Invalid),
    };
    if s.starts_with("https://matrix.to/") || s.starts_with("http://matrix.to/") {
        let uri = MatrixToUri::parse(s).map_err(|_| AddressError::Invalid)?;
        return from_id(uri.id(), uri.via());
    }
    if s.starts_with("matrix:") {
        let uri = MatrixUri::parse(s).map_err(|_| AddressError::Invalid)?;
        return from_id(uri.id(), uri.via());
    }
    if s.starts_with('@') {
        return Err(AddressError::Person);
    }
    let s = if s.starts_with('#') || s.starts_with('!') { s.to_string() } else { format!("#{s}") };
    RoomOrAliasId::parse(&s).map(|id| (id, Vec::new())).map_err(|_| AddressError::Invalid)
}

/// The server an address names (an alias's, else the room ID's or the
/// first `via`), when it names one.
fn address_server(id: &RoomOrAliasId, via: &[OwnedServerName]) -> Option<String> {
    match <&RoomAliasId>::try_from(id) {
        Ok(alias) => Some(alias.server_name().as_str().to_string()),
        Err(_) => id.server_name().map(|s| s.as_str().to_string()).or_else(|| via.first().map(|s| s.as_str().to_string())),
    }
}

/// Whether the main account cannot reach `server`: it lives on the
/// internal homeserver (never federated) and `server` is another one.
fn unreachable_from_main(own_server: Option<&str>, server: Option<&str>) -> bool {
    let internal = matrix::global().is_some_and(|m| m.internal().is_some());
    remote_for_internal(internal, own_server, server)
}

/// See [`unreachable_from_main`].
pub fn remote_for_internal(internal: bool, own_server: Option<&str>, server: Option<&str>) -> bool {
    match (internal, own_server, server) {
        (true, Some(own), Some(s)) => !own.eq_ignore_ascii_case(s),
        _ => false,
    }
}

fn own_server(c: &UserClient) -> Option<String> {
    c.client.user_id().map(|u| u.server_name().as_str().to_string())
}

/// The account to use: the one asked for, else the main one when the
/// address is on its server (or there is no other), else the user's own
/// Matrix account.
async fn pick_account(user: &str, asked: Option<Account>, server: Option<&str>) -> Result<std::sync::Arc<UserClient>, AppError> {
    if let Some(a) = asked {
        return account_client(user, a).await;
    }
    let main = client(user).await?;
    let on_main = match (own_server(&main).as_deref(), server) {
        (Some(own), Some(s)) => own.eq_ignore_ascii_case(s),
        _ => true,
    };
    if on_main {
        return Ok(main);
    }
    match account_client(user, Account::External).await {
        Ok(ext) => Ok(ext),
        Err(_) => Ok(main),
    }
}

#[derive(Deserialize)]
pub struct AddressBody {
    pub address: String,
    #[serde(default)]
    pub account: Option<Account>,
}

async fn address_client(user: &str, b: &AddressBody) -> Result<(std::sync::Arc<UserClient>, OwnedRoomOrAliasId, Vec<OwnedServerName>), AppError> {
    let (id, via) = parse_address(&b.address).map_err(|e| match e {
        AddressError::Invalid => refused(StatusCode::BAD_REQUEST, CHAT_ADDRESS_INVALID, "Not a chat address"),
        AddressError::Person => refused(StatusCode::BAD_REQUEST, CHAT_ADDRESS_PERSON, "This is a person, not a chat"),
    })?;
    let server = address_server(&id, &via);
    let c = pick_account(user, b.account, server.as_deref()).await?;
    if c.account == Account::Main && unreachable_from_main(own_server(&c).as_deref(), server.as_deref()) {
        return Err(refused(
            StatusCode::UNPROCESSABLE_ENTITY,
            CHAT_ADDRESS_REMOTE,
            "This server's chat does not reach other Matrix servers",
        ));
    }
    Ok((c, id, via))
}

/// The answer for a homeserver error while finding or joining a room.
fn join_error(e: &matrix_sdk::Error, failed: &'static str) -> AppError {
    match e.client_api_error_kind() {
        Some(ErrorKind::NotFound) => refused(StatusCode::NOT_FOUND, CHAT_ADDRESS_NOT_FOUND, "No chat has this address"),
        Some(ErrorKind::Forbidden) => refused(StatusCode::FORBIDDEN, CHAT_JOIN_FORBIDDEN, "This chat takes invited people only"),
        _ => {
            tracing::debug!(error = %e, "Matrix: room address");
            refused(StatusCode::BAD_GATEWAY, failed, e.to_string())
        }
    }
}

/// The user's membership of a room, as far as joining it by address goes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Member {
    Joined,
    Invited,
    /// Not in the room nor invited (also left, knocked or banned).
    Out,
}

/// What the join dialog offers for a room address. A shared task board is
/// not a chat (it is left out of the chat list): it opens under Tasks.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AddressAction {
    /// In the chat already: open it.
    Open,
    Accept,
    Join,
    /// Invited people only.
    Closed,
    /// On the board already: open it in Tasks.
    OpenBoard,
    /// Invited to the board: accept as a board, then open it in Tasks.
    AcceptBoard,
    JoinBoard,
    /// Invited people only: the board's owner invites.
    ClosedBoard,
}

impl AddressAction {
    pub fn as_str(self) -> &'static str {
        match self {
            AddressAction::Open => "open",
            AddressAction::Accept => "accept",
            AddressAction::Join => "join",
            AddressAction::Closed => "closed",
            AddressAction::OpenBoard => "open_board",
            AddressAction::AcceptBoard => "accept_board",
            AddressAction::JoinBoard => "join_board",
            AddressAction::ClosedBoard => "closed_board",
        }
    }
}

/// What to offer for a room: membership first (a member is never told the
/// room is for invited people only), then the join rule.
pub fn address_action(member: Member, board: bool, join_rule: Option<&str>) -> AddressAction {
    let closed = matches!(join_rule, Some("invite" | "knock" | "private"));
    match (member, board) {
        (Member::Joined, false) => AddressAction::Open,
        (Member::Joined, true) => AddressAction::OpenBoard,
        (Member::Invited, false) => AddressAction::Accept,
        (Member::Invited, true) => AddressAction::AcceptBoard,
        (Member::Out, false) if closed => AddressAction::Closed,
        (Member::Out, true) if closed => AddressAction::ClosedBoard,
        (Member::Out, false) => AddressAction::Join,
        (Member::Out, true) => AddressAction::JoinBoard,
    }
}

/// Whether the homeserver has the user in the room: a room joined in another
/// client can be an invite here, or not here at all, until the sync brings
/// the join (sliding sync does not always send it).
async fn joined_at_server(c: &UserClient, rid: &RoomId) -> bool {
    match c.client.send(matrix_sdk::ruma::api::client::membership::joined_rooms::v3::Request::new()).await {
        Ok(r) => r.joined_rooms.iter().any(|x| x == rid),
        Err(e) => {
            tracing::debug!(error = %e, "Matrix: joined rooms");
            false
        }
    }
}

/// The user's membership of `rid`: the client's, else what the preview saw,
/// with the homeserver asked whether the user is in it.
async fn membership(c: &UserClient, rid: &RoomId, seen: Option<RoomState>) -> Member {
    let local = c.client.get_room(rid).map(|r| r.state());
    if local == Some(RoomState::Joined) || seen == Some(RoomState::Joined) || joined_at_server(c, rid).await {
        Member::Joined
    } else if local == Some(RoomState::Invited) || seen == Some(RoomState::Invited) {
        Member::Invited
    } else {
        Member::Out
    }
}

/// The room type in the room's create event (`None`: none, or not readable:
/// only a member reads a private room's state).
async fn create_type(c: &UserClient, rid: &RoomId) -> Option<String> {
    let req = get_state_event_for_key::v3::Request::new(rid.to_owned(), StateEventType::RoomCreate, String::new());
    let resp = c.client.send(req).await.ok()?;
    let v: Value = serde_json::from_str(resp.event_or_content.get()).ok()?;
    // The content, or (`format=event`) the whole event.
    v.get("type").or_else(|| v.pointer("/content/type")).and_then(Value::as_str).map(str::to_string)
}

/// Whether `rid` is a shared task board, by the type the preview found, the
/// client's copy of the room (an invite's state included), else the create
/// event itself when the user is in the room.
async fn is_board_room(c: &UserClient, rid: &RoomId, previewed: Option<&RoomType>, joined: bool) -> bool {
    if let Some(t) = previewed {
        return t.to_string() == shared::ROOM_TYPE;
    }
    if c.client.get_room(rid).is_some_and(|r| boards::is_board(&r)) {
        return true;
    }
    joined && create_type(c, rid).await.as_deref() == Some(shared::ROOM_TYPE)
}

/// The room ID an address leads to.
async fn room_id_of(c: &UserClient, id: &RoomOrAliasId) -> Result<OwnedRoomId, AppError> {
    match <&RoomAliasId>::try_from(id) {
        Ok(alias) => Ok(c.client.resolve_room_alias(alias).await.map_err(|e| join_error(&matrix_sdk::Error::from(e), CHAT_JOIN_FAILED))?.room_id),
        Err(_) => <&RoomId>::try_from(id).map(ToOwned::to_owned).map_err(|_| refused(StatusCode::BAD_REQUEST, CHAT_ADDRESS_INVALID, "Not a chat address")),
    }
}

/// `POST /api/chat/address`: what a room address leads to, before joining.
/// `action` says what the dialog offers ([`AddressAction`]); `is_board`: a
/// shared task board (opened under Tasks, not in the chat).
pub async fn address_preview(Extension(session): Extension<SessionState>, Json(b): Json<AddressBody>) -> Result<Response, AppError> {
    let (c, id, via) = address_client(&session.user_hash, &b).await?;
    let state_name = |s: RoomState| match s {
        RoomState::Joined => "joined",
        RoomState::Invited => "invited",
        RoomState::Left => "left",
        RoomState::Knocked => "knocked",
        RoomState::Banned => "banned",
    };
    let member_name = |m: Member| match m {
        Member::Joined => Some("joined"),
        Member::Invited => Some("invited"),
        Member::Out => None,
    };
    let preview = match c.client.get_room_preview(&id, via).await {
        Ok(p) => p,
        Err(e) if matches!(e.client_api_error_kind(), Some(ErrorKind::NotFound)) => return Err(join_error(&e, CHAT_JOIN_FAILED)),
        // No summary to be had (a private room, or a homeserver without
        // the summary API): the room is there, joining will tell the rest.
        Err(e) => {
            tracing::debug!(error = %e, "Matrix: room preview");
            let rid = room_id_of(&c, &id).await?;
            let member = membership(&c, &rid, None).await;
            let board = is_board_room(&c, &rid, None, member == Member::Joined).await;
            let state = member_name(member).or_else(|| c.client.get_room(&rid).map(|r| state_name(r.state())));
            let alias = <&RoomAliasId>::try_from(&*id).ok().map(|a| a.as_str().to_string());
            return Ok(Json(json!({
                "room": rid.as_str(), "alias": alias, "name": null, "topic": null, "avatar": null, "members": null,
                "join_rule": null, "state": state, "is_space": false, "is_board": board,
                "action": address_action(member, board, None).as_str(), "account": c.account.as_str(),
            }))
            .into_response());
        }
    };
    let join_rule = preview
        .join_rule
        .as_ref()
        .and_then(|j| serde_json::to_value(j).ok())
        .and_then(|v| v["join_rule"].as_str().map(str::to_string));
    let member = membership(&c, &preview.room_id, preview.state).await;
    let board = is_board_room(&c, &preview.room_id, preview.room_type.as_ref(), member == Member::Joined).await;
    let state = member_name(member).or_else(|| preview.state.map(state_name));
    // A room the user is in: its own name (the SDK's computed name can be
    // "Empty Room" before the room's state has synced).
    let name = c.client.get_room(&preview.room_id).and_then(|r| r.name()).or(preview.name.clone());
    Ok(Json(json!({
        "room": preview.room_id.as_str(),
        "alias": preview.canonical_alias.as_ref().map(|a| a.as_str()),
        "name": name,
        "topic": preview.topic,
        "avatar": preview.avatar_url.as_ref().map(|u| u.as_str()),
        "members": preview.num_joined_members,
        "join_rule": join_rule,
        "state": state,
        "is_space": preview.room_type == Some(RoomType::Space),
        "is_board": board,
        "action": address_action(member, board, join_rule.as_deref()).as_str(),
        "account": c.account.as_str(),
    }))
    .into_response())
}

/// `POST /api/chat/address/join`: join the room an address leads to (or
/// accept its invite); the chat list gets it at the next sync → `{room,
/// joined, account}`. A shared task board is joined as a board (as under
/// Tasks; one the user is in already gets its list if Rave has none yet)
/// → also `{board: true, list, board_joined}` (`board_joined`: the user was
/// not in the board's room before, so the browser says where it went).
pub async fn address_join(
    Extension(session): Extension<SessionState>,
    Extension(pool): Extension<Arc<db::pool::DbPoolManager>>,
    Json(b): Json<AddressBody>,
) -> Result<Response, AppError> {
    let user = session.user_hash.clone();
    let (c, id, via) = address_client(&user, &b).await?;
    let rid = room_id_of(&c, &id).await?;
    let member = membership(&c, &rid, None).await;
    let mut board = is_board_room(&c, &rid, None, member == Member::Joined).await;
    // A room the user is not in: its summary may say it is a board, so the
    // board limit is checked before joining.
    if !board
        && member != Member::Joined
        && let Ok(p) = c.client.get_room_preview(&id, via.clone()).await
    {
        board = p.room_type.as_ref().is_some_and(|t| t.to_string() == shared::ROOM_TYPE);
    }
    if board && member != Member::Joined {
        let (account, rid2) = (c.account.as_str(), rid.to_string());
        let (known, count) = db::pool::with_user_db(&pool, &user, move |conn| Ok((shared::list_for_room(conn, account, &rid2)?, shared::count(conn)?)))
            .await
            .map_err(|e| AppError::InternalError(format!("Database error: {e}")))?;
        if over_board_limit(known.is_some(), count) {
            return Err(refused(StatusCode::FORBIDDEN, super::boards::LIMIT, "You are on as many shared boards as Rave allows"));
        }
    }
    let local = c.client.get_room(&rid).filter(|r| r.state() == RoomState::Joined);
    // A board the user is in or invited to joins as a board: a room joined
    // in another client that is still an invite (or unknown) here is joined
    // again; nothing changes on the server, the client records it as joined.
    let mut joined_now = false;
    let room = match local {
        Some(r) => r,
        None if board && member == Member::Invited => c.client.get_room(&rid).ok_or_else(|| refused(StatusCode::NOT_FOUND, CHAT_ADDRESS_NOT_FOUND, "No chat has this address"))?,
        None => {
            let r = c.client.join_room_by_id_or_alias(&id, &via).await.map_err(|e| join_error(&e, CHAT_JOIN_FAILED))?;
            joined_now = member != Member::Joined;
            r
        }
    };
    // A room joined just now: a board's type is readable once in it.
    if !board && member == Member::Out {
        board = is_board_room(&c, &rid, None, true).await;
    }
    let mut out = json!({ "room": room.room_id().as_str(), "joined": true, "account": c.account.as_str() });
    if board {
        // An invite is accepted by open_board, after its limit check.
        let join = room.state() != RoomState::Joined;
        let leave = room.clone();
        match super::boards::open_board(&pool, &user, &c, room, join).await {
            Ok(list) => out["list"] = list,
            Err(e) => {
                // Over the board limit after all (a board found only once
                // in it, or another joined meanwhile): out again.
                if joined_now
                    && matches!(&e, AppError::Status { code, .. } if *code == super::boards::LIMIT)
                    && let Err(err) = leave.leave().await
                {
                    tracing::info!(error = %err, "Boards: a board room over the limit not left");
                }
                return Err(e);
            }
        }
        out["board"] = json!(true);
        out["board_joined"] = json!(board_joined(member));
    }
    Ok(Json(out).into_response())
}

/// Whether joining a board by address goes over the board limit: a board
/// Rave has no list for yet, with `count` boards already.
pub fn over_board_limit(has_list: bool, count: i64) -> bool {
    !has_list && count >= shared::MAX_SHARED_BOARDS
}

/// Whether the user came onto a board by this join (`before`: their
/// membership before it), so the browser says where it went.
pub fn board_joined(before: Member) -> bool {
    before != Member::Joined
}

// ---------------------------------------------------------------------------
// Matrix people

#[derive(Deserialize)]
pub struct PeopleBody {
    #[serde(default)]
    pub account: Option<Account>,
    #[serde(default)]
    pub query: String,
}

/// Whether a Matrix user belongs to one of this server's bridges (a bot or
/// a ghost): people on networks are found through the network instead.
fn bridge_user(mxid: &str) -> bool {
    matrix::global().and_then(|m| m.bridges()).is_some_and(|b| b.configs().any(|cfg| cfg.is_bridge_user(mxid)))
}

/// `@query:server` when `query` is a whole user name (Matrix's local part
/// characters, in lower case), else `None`.
pub fn local_user(query: &str, server: &str) -> Option<OwnedUserId> {
    let q = query.trim().to_lowercase();
    let ok = !q.is_empty() && q.len() <= 64 && q.chars().all(|ch| ch.is_ascii_lowercase() || ch.is_ascii_digit() || "._=-/".contains(ch));
    if !ok {
        return None;
    }
    UserId::parse(format!("@{q}:{server}")).ok()
}

/// `POST /api/chat/people`: people on Matrix for a new chat.
pub async fn people(Extension(session): Extension<SessionState>, Json(b): Json<PeopleBody>) -> Result<Response, AppError> {
    too_long(&b.query)?;
    let c = account_client(&session.user_hash, b.account.unwrap_or_default()).await?;
    let query = b.query.trim();
    let mut out: Vec<Value> = Vec::new();
    // A full Matrix ID is offered as typed, found or not.
    if let Ok(uid) = UserId::parse(query)
        && !c.meta.is_own(uid.as_str())
        && !bridge_user(uid.as_str())
    {
        out.push(json!({ "id": uid.as_str(), "mxid": uid.as_str(), "name": null, "avatar": null }));
    }
    // A user name on the account's own server, typed in full: the user
    // directory only lists people who share a room with the user, so
    // someone on the same server they have never talked to is found by
    // their exact name (`bo` for @bo:server), never by a part of it.
    if let Some(uid) = own_server(&c).and_then(|s| local_user(query, &s))
        && !c.meta.is_own(uid.as_str())
        && !bridge_user(uid.as_str())
        && let Ok(p) = c.client.account().fetch_user_profile_of(&uid).await
    {
        out.push(json!({
            "id": uid.as_str(),
            "mxid": uid.as_str(),
            "name": p.get("displayname").and_then(|v| v.as_str()),
            "avatar": p.get("avatar_url").and_then(|v| v.as_str()).filter(|u| crate::matrix::rooms::valid_mxc(u)),
        }));
    }
    if !query.is_empty() {
        match c.client.search_users(query, MAX_RESULTS as u64).await {
            Ok(r) => {
                for u in r.results {
                    let id = u.user_id.as_str();
                    if c.meta.is_own(id) || bridge_user(id) || out.iter().any(|p| p["mxid"] == id) {
                        continue;
                    }
                    out.push(json!({
                        "id": id,
                        "mxid": id,
                        "name": u.display_name,
                        "avatar": u.avatar_url.as_ref().map(|a| a.as_str()),
                    }));
                }
            }
            Err(e) => tracing::debug!(error = %e, "Matrix: user directory search"),
        }
    }
    out.truncate(MAX_RESULTS);
    Ok(Json(json!({ "people": out, "account": c.account.as_str() })).into_response())
}

#[derive(Deserialize)]
pub struct NewBody {
    #[serde(default)]
    pub account: Option<Account>,
    pub people: Vec<String>,
    #[serde(default)]
    pub name: Option<String>,
}

/// The people of a new chat as Matrix IDs, without the user and repeats.
fn people_ids(c: &UserClient, people: &[String]) -> Result<Vec<OwnedUserId>, AppError> {
    if people.is_empty() || people.len() > MAX_PEOPLE {
        return Err(AppError::BadRequest("between 1 and 50 people".to_string()));
    }
    let mut out: Vec<OwnedUserId> = Vec::new();
    for p in people {
        let uid = UserId::parse(p.trim()).map_err(|_| AppError::BadRequest("bad user id".to_string()))?;
        if c.meta.is_own(uid.as_str()) {
            continue;
        }
        if !out.contains(&uid) {
            out.push(uid);
        }
    }
    if out.is_empty() {
        return Err(refused(StatusCode::BAD_REQUEST, CHAT_NEW_OWN, "This is you"));
    }
    Ok(out)
}

/// `POST /api/chat/new`: a chat with people on Matrix.
pub async fn new_chat(Extension(session): Extension<SessionState>, Json(b): Json<NewBody>) -> Result<Response, AppError> {
    let c = account_client(&session.user_hash, b.account.unwrap_or_default()).await?;
    let ids = people_ids(&c, &b.people)?;
    let name = b.name.as_deref().map(str::trim).filter(|n| !n.is_empty()).map(str::to_string);
    if let Some(n) = &name {
        too_long(n)?;
    }
    if ids.iter().any(|u| bridge_user(u.as_str())) {
        return Err(refused(StatusCode::UNPROCESSABLE_ENTITY, CHAT_DM_UNSUPPORTED, "People on networks are reached through the network"));
    }
    if c.account == Account::Main {
        let own = own_server(&c);
        if ids.iter().any(|u| unreachable_from_main(own.as_deref(), Some(u.server_name().as_str()))) {
            return Err(refused(
                StatusCode::UNPROCESSABLE_ENTITY,
                CHAT_ADDRESS_REMOTE,
                "This server's chat does not reach other Matrix servers",
            ));
        }
    }
    let failed = |e: matrix_sdk::Error| refused(StatusCode::BAD_GATEWAY, CHAT_NEW_FAILED, e.to_string());
    if let [one] = ids.as_slice()
        && name.is_none()
    {
        let _one_at_a_time = dm_lock(&c).await;
        if let Some(found) = existing(&c, one, &[]).await {
            return Ok(answer(found.as_str(), false, true, 0));
        }
        let dm = c.client.create_dm(one).await.map_err(failed)?;
        remember_dm(&c, one, dm.room_id());
        return Ok(answer(dm.room_id().as_str(), true, true, 0));
    }
    let initial_state = vec![InitialStateEvent::with_empty_state_key(RoomEncryptionEventContent::with_recommended_defaults()).to_raw_any()];
    let mut req = create_room::v3::Request::new();
    req.invite = ids;
    req.name = name;
    req.preset = Some(create_room::v3::RoomPreset::PrivateChat);
    req.initial_state = initial_state;
    let room = c.client.create_room(req).await.map_err(failed)?;
    Ok(answer(room.room_id().as_str(), true, true, 0))
}

fn answer(room: &str, created: bool, joined: bool, failed: usize) -> Response {
    Json(json!({ "room": room, "created": created, "joined": joined, "failed": failed })).into_response()
}

// ---------------------------------------------------------------------------
// Network people and chats

/// What the bridge's capabilities offer for starting chats, as the
/// browser needs it.
pub fn summarize_caps(caps: &Value) -> Value {
    let ri = &caps["resolve_identifier"];
    let flag = |k: &str| ri[k].as_bool().unwrap_or(false);
    let group = group_type(caps).map(|(kind, spec)| {
        json!({
            "type": kind,
            "min": spec["participants"]["min_length"].as_u64().unwrap_or(1),
            "max": spec["participants"]["max_length"].as_u64(),
            "name": spec["name"]["allowed"].as_bool().unwrap_or(false),
            "name_required": spec["name"]["required"].as_bool().unwrap_or(false),
        })
    });
    json!({
        "search": flag("search"),
        "contacts": flag("contact_list"),
        "lookup": { "phone": flag("lookup_phone") || flag("any_phone"), "email": flag("lookup_email"), "username": flag("lookup_username") },
        "dm": flag("create_dm"),
        "group": group,
    })
}

/// The group type to create: `group` when the network has it, else the
/// first (by name) that takes participants.
pub fn group_type(caps: &Value) -> Option<(String, Value)> {
    let types = caps["group_creation"].as_object()?;
    let takes_people = |spec: &Value| spec["participants"]["allowed"].as_bool().unwrap_or(false);
    if let Some(spec) = types.get("group").filter(|s| takes_people(s)) {
        return Some(("group".to_string(), spec.clone()));
    }
    let mut names: Vec<&String> = types.keys().collect();
    names.sort();
    names.into_iter().find(|k| takes_people(&types[*k])).map(|k| (k.clone(), types[k].clone()))
}

/// Why a group of `n` people (besides the user) cannot be made as asked.
pub fn group_problem(spec: &Value, n: usize, has_name: bool) -> Option<&'static str> {
    let min = spec["participants"]["min_length"].as_u64().unwrap_or(1) as usize;
    let max = spec["participants"]["max_length"].as_u64().map(|m| m as usize).filter(|m| *m > 0);
    if n < min || max.is_some_and(|m| n > m) {
        return Some(CHAT_GROUP_SIZE);
    }
    if spec["name"]["required"].as_bool().unwrap_or(false) && !has_name {
        return Some(CHAT_GROUP_NAME_REQUIRED);
    }
    None
}

/// What a typed query could be looked up as on the network, when the
/// network can: a phone number (digits, maybe `+`, spaces, dashes,
/// brackets; 6 digits or more), an email address, or one word as a user name.
pub fn lookup_identifier(query: &str, phone: bool, email: bool, username: bool) -> Option<String> {
    let q = query.trim();
    if q.is_empty() {
        return None;
    }
    let digits: String = q.chars().filter(char::is_ascii_digit).collect();
    let phone_like = q.chars().all(|ch| ch.is_ascii_digit() || " +-().".contains(ch)) && digits.len() >= 6;
    if phone_like {
        return phone.then(|| if q.trim_start().starts_with('+') { format!("+{digits}") } else { digits });
    }
    if q.contains('@') && !q.starts_with('@') && q.rsplit('@').next().is_some_and(|d| d.contains('.')) && !q.contains(' ') {
        return email.then(|| q.to_string());
    }
    if username && !q.contains(char::is_whitespace) {
        return Some(q.trim_start_matches('@').to_string());
    }
    None
}

/// Lower case without accents, for matching names as people type them.
fn fold(s: &str) -> String {
    s.chars()
        .flat_map(char::to_lowercase)
        .map(|ch| match ch {
            'á' | 'à' | 'â' | 'ã' | 'å' | 'ä' => 'a',
            'é' | 'è' | 'ê' | 'ë' => 'e',
            'í' | 'ì' | 'î' | 'ï' => 'i',
            'ó' | 'ò' | 'ô' | 'õ' | 'ö' | 'ø' => 'o',
            'ú' | 'ù' | 'û' | 'ü' => 'u',
            'ç' => 'c',
            'ñ' => 'n',
            other => other,
        })
        .collect()
}

/// A person from the bridge as the browser gets it: `{id, mxid, name,
/// avatar, identifiers, dm_room}`; `None` without an ID.
pub fn person(v: &Value) -> Option<Value> {
    let id = v["id"].as_str().filter(|s| !s.is_empty())?;
    let avatar = v["avatar_url"].as_str().filter(|u| crate::matrix::rooms::valid_mxc(u));
    Some(json!({
        "id": id,
        "mxid": v["mxid"].as_str().filter(|s| !s.is_empty()),
        "name": v["name"].as_str().filter(|s| !s.is_empty()),
        "avatar": avatar,
        "identifiers": v["identifiers"].as_array().cloned().unwrap_or_default(),
        "dm_room": v["dm_room_mxid"].as_str().filter(|s| !s.is_empty()),
    }))
}

/// The contacts that match every word of `query` in their name or one of
/// their identifiers (all of them for an empty query), by name.
pub fn match_people(contacts: &[Value], query: &str, limit: usize) -> Vec<Value> {
    let words: Vec<String> = fold(query).split_whitespace().map(str::to_string).collect();
    let digits: String = query.chars().filter(char::is_ascii_digit).collect();
    let mut out: Vec<Value> = contacts
        .iter()
        .filter(|p| {
            let name = fold(p["name"].as_str().unwrap_or_default());
            let ids: Vec<String> = p["identifiers"].as_array().into_iter().flatten().filter_map(|i| i.as_str()).map(fold).collect();
            let by_digits = digits.len() >= 3 && ids.iter().any(|i| i.chars().filter(char::is_ascii_digit).collect::<String>().contains(&digits));
            by_digits || words.iter().all(|w| name.contains(w.as_str()) || ids.iter().any(|i| i.contains(w.as_str())))
        })
        .cloned()
        .collect();
    out.sort_by_key(|p| (p["name"].is_null(), fold(p["name"].as_str().unwrap_or_default())));
    out.truncate(limit);
    out
}

/// (user, bridge, login) → when fetched, the contacts.
type ContactsCache = Mutex<HashMap<(String, String, String), (Instant, Vec<Value>)>>;

fn contacts_cache() -> &'static ContactsCache {
    static CACHE: OnceLock<ContactsCache> = OnceLock::new();
    CACHE.get_or_init(Default::default)
}

/// A login's contacts, kept a few minutes so typing a search does not ask
/// the network each time.
pub(crate) async fn contacts_of(prov: &Provisioner, user: &str, mxid: &str, bridge: &str, login: Option<&str>) -> Result<Vec<Value>, AppError> {
    let key = (user.to_string(), bridge.to_string(), login.unwrap_or_default().to_string());
    if let Some((at, list)) = contacts_cache().lock().unwrap().get(&key)
        && at.elapsed() < CONTACTS_TTL
    {
        return Ok(list.clone());
    }
    let v = prov.contacts(mxid, login).await.map_err(|e| login_error(LoginError::Bridge(e)))?;
    let list: Vec<Value> = v["contacts"].as_array().into_iter().flatten().filter_map(person).collect();
    let mut cache = contacts_cache().lock().unwrap();
    cache.retain(|_, (at, _)| at.elapsed() < CONTACTS_TTL);
    if cache.len() >= CONTACTS_KEPT {
        cache.clear();
    }
    cache.insert(key, (Instant::now(), list.clone()));
    Ok(list)
}

/// The bridge, its provisioner and the user's main Matrix ID.
async fn bridge_for(user: &str, id: &str) -> Result<(std::sync::Arc<UserClient>, &'static Provisioner, String, String), AppError> {
    let m = matrix::global().ok_or_else(|| AppError::ServiceUnavailable("Chat is not set up".to_string()))?;
    let bridges = m.bridges().ok_or_else(|| AppError::NotFound("This server has no bridges".to_string()))?;
    let cfg = bridges.configs().find(|c| c.id == id).ok_or_else(|| AppError::NotFound("No such bridge".to_string()))?;
    let prov = bridges.provisioner(id).ok_or_else(|| AppError::NotFound("No such bridge".to_string()))?;
    let c = client(user).await?;
    let mxid = c.client.user_id().map(|u| u.to_string()).ok_or_else(|| AppError::NotFound("Chat is not on".to_string()))?;
    Ok((c, prov, mxid, cfg.id.clone()))
}

/// The user's login to act through: the one asked for when it is theirs,
/// else their only one; with its key as rooms name logins.
async fn login_of(prov: &Provisioner, mxid: &str, bridge: &str, asked: Option<&str>) -> Result<(String, String), AppError> {
    let whoami = prov.whoami(mxid).await.map_err(|e| login_error(LoginError::Bridge(e)))?;
    let network = crate::matrix::rooms::canonical_network(whoami["network"]["network_id"].as_str().unwrap_or(bridge)).to_string();
    let ids: Vec<String> = whoami["logins"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|l| l["id"].as_str().filter(|s| !s.is_empty()).map(str::to_string))
        .collect();
    let id = match (asked, ids.as_slice()) {
        (Some(a), _) if ids.iter().any(|i| i == a) => a.to_string(),
        (None, [one]) => one.clone(),
        _ => return Err(refused(StatusCode::BAD_REQUEST, CHAT_NO_LOGIN, "Sign in to this network first, or choose one of your accounts")),
    };
    let key = crate::matrix::mute::login_key(&network, &id);
    Ok((id, key))
}

/// `GET /api/chat/bridges/{id}/capabilities`.
pub async fn bridge_capabilities(Extension(session): Extension<SessionState>, Path(id): Path<String>) -> Result<Response, AppError> {
    let (_, prov, mxid, _) = bridge_for(&session.user_hash, &id).await?;
    let caps = prov.capabilities(&mxid).await.map_err(|e| login_error(LoginError::Bridge(e)))?;
    Ok(Json(summarize_caps(&caps)).into_response())
}

#[derive(Deserialize)]
pub struct BridgePeopleBody {
    #[serde(default)]
    pub login_id: Option<String>,
    #[serde(default)]
    pub query: String,
}

/// `POST /api/chat/bridges/{id}/people`.
pub async fn bridge_people(
    Extension(session): Extension<SessionState>,
    Path(id): Path<String>,
    Json(b): Json<BridgePeopleBody>,
) -> Result<Response, AppError> {
    too_long(&b.query)?;
    let (_, prov, mxid, bridge) = bridge_for(&session.user_hash, &id).await?;
    let (login, _) = login_of(prov, &mxid, &bridge, b.login_id.as_deref()).await?;
    let caps = summarize_caps(&prov.capabilities(&mxid).await.map_err(|e| login_error(LoginError::Bridge(e)))?);
    let query = b.query.trim();
    let mut out: Vec<Value> = Vec::new();
    let lookup = lookup_identifier(
        query,
        caps["lookup"]["phone"].as_bool().unwrap_or(false),
        caps["lookup"]["email"].as_bool().unwrap_or(false),
        caps["lookup"]["username"].as_bool().unwrap_or(false),
    );
    if let Some(ident) = lookup {
        match prov.resolve_identifier(&mxid, &ident, Some(&login)).await {
            Ok(v) => out.extend(person(&v)),
            Err(e) if e.is_client_error() => {}
            Err(e) => tracing::debug!(bridge = %bridge, error = %e, "Bridge lookup failed"),
        }
    }
    let source = if caps["search"].as_bool() == Some(true) {
        if !query.is_empty() {
            let v = prov.search_users(&mxid, Some(&login), query).await.map_err(|e| login_error(LoginError::Bridge(e)))?;
            out.extend(v["results"].as_array().into_iter().flatten().filter_map(person));
        }
        "search"
    } else if caps["contacts"].as_bool() == Some(true) {
        let all = contacts_of(prov, &session.user_hash, &mxid, &bridge, Some(&login)).await?;
        out.extend(match_people(&all, query, MAX_RESULTS));
        "contacts"
    } else {
        "none"
    };
    let mut seen = std::collections::HashSet::new();
    out.retain(|p| seen.insert(p["id"].as_str().unwrap_or_default().to_string()));
    out.truncate(MAX_RESULTS);
    Ok(Json(json!({ "people": out, "source": source, "login_id": login })).into_response())
}

#[derive(Deserialize)]
pub struct BridgePerson {
    /// The network user ID.
    pub id: String,
    /// Its ghost, when known.
    #[serde(default)]
    pub mxid: Option<String>,
}

#[derive(Deserialize)]
pub struct BridgeChatBody {
    #[serde(default)]
    pub login_id: Option<String>,
    pub people: Vec<BridgePerson>,
    #[serde(default)]
    pub name: Option<String>,
}

/// What to hand the bridge for a person: their ghost when known (bridgev2
/// takes it as an identifier), else the network ID.
fn identifier(p: &BridgePerson) -> &str {
    p.mxid.as_deref().filter(|m| !m.is_empty()).unwrap_or(&p.id)
}

/// `POST /api/chat/bridges/{id}/chats`.
pub async fn bridge_chat(
    Extension(session): Extension<SessionState>,
    Path(id): Path<String>,
    Json(b): Json<BridgeChatBody>,
) -> Result<Response, AppError> {
    if b.people.is_empty() || b.people.len() > MAX_PEOPLE {
        return Err(AppError::BadRequest("between 1 and 50 people".to_string()));
    }
    if b.people.iter().any(|p| p.id.is_empty() || p.id.len() > MAX_TEXT || p.mxid.as_ref().is_some_and(|m| m.len() > MAX_TEXT)) {
        return Err(AppError::BadRequest("bad person".to_string()));
    }
    let name = b.name.as_deref().map(str::trim).filter(|n| !n.is_empty()).map(str::to_string);
    if let Some(n) = &name {
        too_long(n)?;
    }
    let (c, prov, mxid, bridge) = bridge_for(&session.user_hash, &id).await?;
    let (login, key) = login_of(prov, &mxid, &bridge, b.login_id.as_deref()).await?;
    let caps = prov.capabilities(&mxid).await.map_err(|e| login_error(LoginError::Bridge(e)))?;
    let bridge_failed = |e| login_error(LoginError::Bridge(e));

    if let [one] = b.people.as_slice()
        && name.is_none()
    {
        let ghost = one.mxid.as_deref().and_then(|m| UserId::parse(m).ok());
        let _one_at_a_time = dm_lock(&c).await;
        if let Some(ghost) = &ghost
            && let Some(found) = existing(&c, ghost, std::slice::from_ref(&key)).await
        {
            return Ok(answer(found.as_str(), false, true, 0));
        }
        if caps["resolve_identifier"]["create_dm"].as_bool() == Some(false) {
            return Err(refused(StatusCode::UNPROCESSABLE_ENTITY, CHAT_DM_UNSUPPORTED, "This network cannot start chats from here"));
        }
        let resp = prov.create_dm(&mxid, identifier(one), Some(&login)).await.map_err(bridge_failed)?;
        let rid = resp["dm_room_mxid"]
            .as_str()
            .and_then(|r| RoomId::parse(r).ok())
            .ok_or_else(|| refused(StatusCode::BAD_GATEWAY, CHAT_NEW_FAILED, "The bridge gave no chat"))?;
        let was_joined = c.client.get_room(&rid).is_some_and(|r| r.state() == RoomState::Joined);
        let now_joined = was_joined || wait_joined(&c.client, &rid).await;
        if let Some(ghost) = &ghost {
            remember_dm(&c, ghost, &rid);
        }
        return Ok(answer(rid.as_str(), !was_joined, now_joined, 0));
    }

    let Some((kind, spec)) = group_type(&caps) else {
        return Err(refused(StatusCode::UNPROCESSABLE_ENTITY, CHAT_GROUP_UNSUPPORTED, "This network cannot start groups from here"));
    };
    if let Some(code) = group_problem(&spec, b.people.len(), name.is_some()) {
        return Err(refused(StatusCode::BAD_REQUEST, code, "This network does not take this group"));
    }
    let mut params = json!({ "participants": b.people.iter().map(identifier).collect::<Vec<_>>() });
    if let Some(n) = &name
        && spec["name"]["allowed"].as_bool().unwrap_or(false)
    {
        params["name"] = json!({ "name": n });
    }
    let resp = prov.create_group(&mxid, &kind, Some(&login), &params).await.map_err(bridge_failed)?;
    let rid = resp["mxid"]
        .as_str()
        .and_then(|r| RoomId::parse(r).ok())
        .ok_or_else(|| refused(StatusCode::BAD_GATEWAY, CHAT_NEW_FAILED, "The bridge gave no chat"))?;
    let failed = resp["failed_participants"].as_object().map(|m| m.len()).unwrap_or(0);
    let was_joined = c.client.get_room(&rid).is_some_and(|r| r.state() == RoomState::Joined);
    let now_joined = was_joined || wait_joined(&c.client, &rid).await;
    Ok(answer(rid.as_str(), !was_joined, now_joined, failed))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn joining_a_board_by_address() {
        assert!(board_joined(Member::Out), "joined from a link");
        assert!(board_joined(Member::Invited));
        assert!(!board_joined(Member::Joined));
        assert!(over_board_limit(false, shared::MAX_SHARED_BOARDS));
        assert!(!over_board_limit(true, shared::MAX_SHARED_BOARDS), "one Rave has a list for");
        assert!(!over_board_limit(false, shared::MAX_SHARED_BOARDS - 1));
    }

    #[test]
    fn what_an_address_offers() {
        use AddressAction::*;
        use Member::*;
        // A member is never told the room takes invited people only (the
        // board joined in Element, then looked up by its matrix.to link).
        assert_eq!(address_action(Joined, false, Some("invite")), Open);
        assert_eq!(address_action(Joined, true, Some("invite")), OpenBoard);
        assert_eq!(address_action(Joined, true, None), OpenBoard);
        // Invited: accepted, a board as a board.
        assert_eq!(address_action(Invited, false, Some("invite")), Accept);
        assert_eq!(address_action(Invited, true, Some("invite")), AcceptBoard);
        // Neither: the join rule decides.
        assert_eq!(address_action(Out, false, Some("invite")), Closed);
        assert_eq!(address_action(Out, false, Some("knock")), Closed);
        assert_eq!(address_action(Out, true, Some("invite")), ClosedBoard);
        assert_eq!(address_action(Out, false, Some("public")), Join);
        assert_eq!(address_action(Out, true, Some("public")), JoinBoard);
        // Unknown join rule (no summary): joining tells.
        assert_eq!(address_action(Out, false, None), Join);
        assert_eq!(OpenBoard.as_str(), "open_board");
        assert_eq!(ClosedBoard.as_str(), "closed_board");
    }

    #[test]
    fn addresses() {
        let ok = |s: &str| parse_address(s).map(|(id, via)| (id.to_string(), via.iter().map(|v| v.to_string()).collect::<Vec<_>>()));
        assert_eq!(ok("#general:example.com"), Ok(("#general:example.com".into(), vec![])));
        assert_eq!(ok("  general:example.com "), Ok(("#general:example.com".into(), vec![])));
        assert_eq!(ok("!abc:example.com"), Ok(("!abc:example.com".into(), vec![])));
        assert_eq!(ok("https://matrix.to/#/%23dev:example.org"), Ok(("#dev:example.org".into(), vec![])));
        assert_eq!(
            ok("https://matrix.to/#/!abc:example.org?via=example.net"),
            Ok(("!abc:example.org".into(), vec!["example.net".to_string()]))
        );
        assert_eq!(ok("https://matrix.to/#/!abc:example.org/$ev?via=example.net").map(|x| x.0), Ok("!abc:example.org".into()));
        assert_eq!(ok("matrix:r/dev:example.org"), Ok(("#dev:example.org".into(), vec![])));
        assert_eq!(parse_address("@bo:example.com").unwrap_err(), AddressError::Person);
        assert_eq!(parse_address("https://matrix.to/#/@bo:example.com").unwrap_err(), AddressError::Person);
        assert_eq!(parse_address("").unwrap_err(), AddressError::Invalid);
        assert_eq!(parse_address("no server").unwrap_err(), AddressError::Invalid);
        assert_eq!(parse_address(&"x".repeat(300)).unwrap_err(), AddressError::Invalid);
    }

    #[test]
    fn whole_user_names() {
        assert_eq!(local_user(" Bo ", "chat.example.com").map(|u| u.to_string()).as_deref(), Some("@bo:chat.example.com"));
        assert_eq!(local_user("bo.ek_1", "chat.example.com").map(|u| u.to_string()).as_deref(), Some("@bo.ek_1:chat.example.com"));
        assert!(local_user("Bo Example", "chat.example.com").is_none());
        assert!(local_user("bo@example.com", "chat.example.com").is_none());
        assert!(local_user("@bo:chat.example.com", "chat.example.com").is_none());
        assert!(local_user("", "chat.example.com").is_none());
        assert!(local_user("åsa", "chat.example.com").is_none());
    }

    #[test]
    fn address_servers() {
        let (id, via) = parse_address("#a:example.com").unwrap();
        assert_eq!(address_server(&id, &via).as_deref(), Some("example.com"));
        let (id, via) = parse_address("https://matrix.to/#/!abc:example.org?via=example.net").unwrap();
        assert_eq!(address_server(&id, &via).as_deref(), Some("example.org"));
    }

    #[test]
    fn internal_homeserver_reaches_itself_only() {
        assert!(remote_for_internal(true, Some("chat.example.com"), Some("example.org")));
        assert!(!remote_for_internal(true, Some("chat.example.com"), Some("Chat.Example.com")));
        assert!(!remote_for_internal(true, Some("chat.example.com"), None));
        assert!(!remote_for_internal(false, Some("example.com"), Some("example.org")));
    }

    fn caps() -> Value {
        json!({
            "resolve_identifier": {"create_dm": true, "lookup_phone": true, "contact_list": true},
            "group_creation": {
                "channel": {"participants": {"allowed": false}},
                "group": {"participants": {"allowed": true, "required": true, "min_length": 2, "max_length": 10}, "name": {"allowed": true, "required": true}}
            }
        })
    }

    #[test]
    fn capabilities_for_the_browser() {
        let s = summarize_caps(&caps());
        assert_eq!(s["contacts"], true);
        assert_eq!(s["search"], false);
        assert_eq!(s["lookup"]["phone"], true);
        assert_eq!(s["dm"], true);
        assert_eq!(s["group"], json!({"type": "group", "min": 2, "max": 10, "name": true, "name_required": true}));
        assert_eq!(summarize_caps(&json!({}))["group"], Value::Null);
        // Without `group`: the first type that takes people.
        let other = json!({"group_creation": {"b": {"participants": {"allowed": true}}, "a": {"participants": {"allowed": false}}}});
        assert_eq!(group_type(&other).map(|g| g.0).as_deref(), Some("b"));
    }

    #[test]
    fn group_limits() {
        let spec = &caps()["group_creation"]["group"];
        assert_eq!(group_problem(spec, 1, true), Some(CHAT_GROUP_SIZE));
        assert_eq!(group_problem(spec, 11, true), Some(CHAT_GROUP_SIZE));
        assert_eq!(group_problem(spec, 3, false), Some(CHAT_GROUP_NAME_REQUIRED));
        assert_eq!(group_problem(spec, 3, true), None);
        assert_eq!(group_problem(&json!({}), 2, false), None);
    }

    #[test]
    fn lookups() {
        assert_eq!(lookup_identifier("+46 70-000 00 02", true, false, false).as_deref(), Some("+46700000002"));
        assert_eq!(lookup_identifier("0700000002", true, false, false).as_deref(), Some("0700000002"));
        assert_eq!(lookup_identifier("0700000002", false, false, true), None);
        assert_eq!(lookup_identifier("12", true, false, false), None);
        assert_eq!(lookup_identifier("bo@example.com", false, true, false).as_deref(), Some("bo@example.com"));
        assert_eq!(lookup_identifier("bo@example.com", false, false, false), None);
        assert_eq!(lookup_identifier("@bo_example", false, false, true).as_deref(), Some("bo_example"));
        assert_eq!(lookup_identifier("Bo Example", true, true, true), None);
        assert_eq!(lookup_identifier("  ", true, true, true), None);
    }

    #[test]
    fn people_from_the_bridge() {
        let p = person(&json!({"id": "u1", "name": "Bo", "avatar_url": "mxc://example.com/abc", "dm_room_mxid": ""})).unwrap();
        assert_eq!(p["avatar"], "mxc://example.com/abc");
        assert_eq!(p["dm_room"], Value::Null);
        assert_eq!(person(&json!({"id": "u2", "avatar_url": "https://example.com/x.png"})).unwrap()["avatar"], Value::Null);
        assert!(person(&json!({"name": "no id"})).is_none());
    }

    #[test]
    fn contact_matching() {
        let list = vec![
            json!({"id": "1", "name": "Åsa Example", "identifiers": ["tel:+46700000002"]}),
            json!({"id": "2", "name": "Bo Sample", "identifiers": ["tel:+46700000003"]}),
            json!({"id": "3", "name": null, "identifiers": ["tel:+46700000004"]}),
        ];
        let ids = |v: Vec<Value>| v.iter().map(|p| p["id"].as_str().unwrap().to_string()).collect::<Vec<_>>();
        assert_eq!(ids(match_people(&list, "asa", 10)), vec!["1"]);
        assert_eq!(ids(match_people(&list, "sam bo", 10)), vec!["2"]);
        assert_eq!(ids(match_people(&list, "0000004", 10)), vec!["3"]);
        assert_eq!(ids(match_people(&list, "", 10)), vec!["1", "2", "3"]);
        assert_eq!(ids(match_people(&list, "", 2)), vec!["1", "2"]);
        assert!(match_people(&list, "nobody", 10).is_empty());
    }
}
