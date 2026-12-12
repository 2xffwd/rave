//! `GET /api/chat/rooms/{id}/members/{user}` (feature `matrix`): a person in
//! a chat, for the profile panel a click on their picture opens →
//! `{user_id, name, avatar, own, bot, membership, network, bridge,
//! identifiers, server}`.
//!
//! - `name` and `avatar` as the timeline shows the sender (the linked
//!   contact's name, else their name in the room, else the global profile's).
//! - `membership`: `join`, `invite`, `leave`, `ban` or `knock`.
//! - `bridge`: `{id, name}` of the bridge whose ghost (or bot) this is: one
//!   of this server's bridges (main account), else, in a bridged room of the
//!   external account, `{id: <network>, name: null}` for a user who looks
//!   like that bridge's ghost (on its bot's server, with the bridge's
//!   profile fields or its ghost prefix). `network`: the bridge's network,
//!   or `matrix` for a Matrix user.
//! - `identifiers`: what the bridge says the person is on the network
//!   (`tel:+46…`, `mailto:…`, a user name), only for a ghost: from the
//!   ghost's membership (`com.beeper.bridge.identifiers`, bridges with
//!   `ghost_extra_profile_info`), else for this server's bridges the
//!   network login's contact list (kept a few minutes, see
//!   [`super::chat_new::contacts_of`]); empty when not known.
//! - 404 when the person never was in the room; 400 for a malformed ID.

use std::time::Duration;

use axum::extract::Path;
use axum::response::{IntoResponse, Response};
use axum::{Extension, Json};
use matrix_sdk::deserialized_responses::RawAnySyncOrStrippedState;
use matrix_sdk::ruma::events::room::member::MembershipState;
use matrix_sdk::ruma::events::StateEventType;
use matrix_sdk::ruma::UserId;
use matrix_sdk::Room;
use serde_json::{json, Value};

use crate::auth::session::SessionState;
use crate::error::AppError;
use crate::matrix::bridges::login_for;
use crate::matrix::{self, Account};

use super::chat::joined;
use super::chat_new::contacts_of;

/// Longest wait for the bridge's contact list (the panel shows without it).
const CONTACTS_WAIT: Duration = Duration::from_secs(4);
/// Most identifiers shown.
const MAX_IDENTIFIERS: usize = 10;

pub async fn profile(
    Extension(session): Extension<SessionState>,
    Path((id, user)): Path<(String, String)>,
) -> Result<Response, AppError> {
    let (c, room) = joined(&session.user_hash, &id).await?;
    let target = UserId::parse(user.as_str()).map_err(|_| AppError::BadRequest("bad user id".to_string()))?;
    let member = match room.get_member_no_sync(&target).await {
        Ok(Some(m)) => Some(m),
        _ => room.get_member(&target).await.ok().flatten(),
    };
    let Some(member) = member else {
        return Err(AppError::NotFound("This person is not in this chat".to_string()));
    };
    let uid = target.as_str();
    let name = c.meta.sender_name(&room, uid).await;
    let avatar = c.meta.sender_avatar(&room, uid).await;
    let own = c.meta.is_own(uid);
    let content = member_content(&room, uid).await;
    let bots = c.meta.bots_of(&room).await;
    let bot = bots.iter().any(|b| b == uid);
    let room_network = c.meta.network(&room).await.filter(|n| n != "matrix");

    let bridges = matrix::global().and_then(|m| m.bridges());
    let ours = bridges.and_then(|b| b.bridge_of(uid));
    let bridge: Option<(String, Option<String>)> = match ours {
        Some(cfg) => Some((cfg.id.clone(), Some(cfg.name.clone()))),
        None => {
            let room_bot = c.meta.bridge_bot(&room).await;
            room_network
                .as_ref()
                .filter(|_| looks_like_ghost(uid, room_bot.as_deref(), &content))
                .map(|n| (n.clone(), None))
        }
    };
    let ghost = bridge.is_some() && !bot && !own;
    let mut ids = if ghost { identifiers(&content) } else { Vec::new() };
    if ids.is_empty()
        && ghost
        && c.account == Account::Main
        && let (Some(cfg), Some(b)) = (ours, bridges)
        && let Some(prov) = b.provisioner(&cfg.id)
        && let Some(mxid) = c.client.user_id().map(|u| u.to_string())
    {
        let logins = c.meta.logins(&room).await;
        let lookup = async {
            let whoami = prov.whoami(&mxid).await.ok()?;
            let login = login_for(&whoami, &logins);
            let list = contacts_of(prov, &session.user_hash, &mxid, &cfg.id, login.as_deref()).await.ok()?;
            list.iter().find(|p| p["mxid"].as_str() == Some(uid)).map(|p| strings(&p["identifiers"]))
        };
        if let Ok(Some(found)) = tokio::time::timeout(CONTACTS_WAIT, lookup).await {
            ids = found;
        }
    }

    let network = match &bridge {
        Some((id, _)) => Some(id.clone()),
        None if !bot => Some("matrix".to_string()),
        None => None,
    };
    Ok(Json(json!({
        "user_id": uid,
        "name": name,
        "avatar": avatar,
        "own": own,
        "bot": bot,
        "membership": membership(member.membership()),
        "network": network,
        "bridge": bridge.map(|(id, name)| json!({ "id": id, "name": name })),
        "identifiers": ids,
        "server": target.server_name().as_str(),
    }))
    .into_response())
}

/// The content of `user`'s membership event in the room (with fields the
/// typed event drops), else an empty object.
async fn member_content(room: &Room, user: &str) -> Value {
    let raw = room.get_state_event(StateEventType::RoomMember, user).await.ok().flatten();
    let json = match &raw {
        Some(RawAnySyncOrStrippedState::Sync(r)) => r.json().get(),
        Some(RawAnySyncOrStrippedState::Stripped(r)) => r.json().get(),
        None => return json!({}),
    };
    serde_json::from_str::<Value>(json).map(|v| v["content"].clone()).unwrap_or_else(|_| json!({}))
}

fn membership(m: &MembershipState) -> &'static str {
    match m {
        MembershipState::Join => "join",
        MembershipState::Invite => "invite",
        MembershipState::Ban => "ban",
        MembershipState::Knock => "knock",
        _ => "leave",
    }
}

/// Non-empty strings of a JSON array, at most [`MAX_IDENTIFIERS`], each
/// trimmed and capped.
fn strings(v: &Value) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for s in v.as_array().into_iter().flatten().filter_map(Value::as_str) {
        let s = crate::matrix::rooms::cap(s.trim(), 200);
        if !s.is_empty() && !out.contains(&s) {
            out.push(s);
        }
        if out.len() >= MAX_IDENTIFIERS {
            break;
        }
    }
    out
}

/// The network identifiers a bridge put in a ghost's membership
/// (`com.beeper.bridge.identifiers`).
pub fn identifiers(content: &Value) -> Vec<String> {
    strings(&content["com.beeper.bridge.identifiers"])
}

/// In a bridged room of an account whose bridges Rave does not know (the
/// external account): whether `user` is the bridge's ghost. On the bot's
/// server, not the bot, and either marked by the bridge in their
/// membership or named with the bot's prefix (`@whatsapp_…` next to
/// `@whatsappbot`).
pub fn looks_like_ghost(user: &str, bot: Option<&str>, content: &Value) -> bool {
    let Some(bot) = bot else { return false };
    if user == bot {
        return false;
    }
    let split = |id: &str| id.strip_prefix('@').and_then(|s| s.split_once(':')).map(|(l, s)| (l.to_string(), s.to_string()));
    let (Some((local, server)), Some((bot_local, bot_server))) = (split(user), split(bot)) else { return false };
    if server != bot_server {
        return false;
    }
    let marked = content.as_object().is_some_and(|o| o.keys().any(|k| k.starts_with("com.beeper.bridge.")));
    let stem = bot_local.strip_suffix("bot").unwrap_or(&bot_local);
    marked || (!stem.is_empty() && local.starts_with(&format!("{stem}_")))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn identifiers_from_membership() {
        let c = json!({
            "membership": "join",
            "displayname": "Anna",
            "com.beeper.bridge.identifiers": ["tel:+46700000001", " ", "tel:+46700000001", "mailto:anna@example.com", 7],
        });
        assert_eq!(identifiers(&c), vec!["tel:+46700000001", "mailto:anna@example.com"]);
        assert!(identifiers(&json!({ "membership": "join" })).is_empty());
        let many: Vec<String> = (0..20).map(|i| format!("x:{i}")).collect();
        assert_eq!(identifiers(&json!({ "com.beeper.bridge.identifiers": many })).len(), MAX_IDENTIFIERS);
    }

    #[test]
    fn ghosts_of_an_unknown_bridge() {
        let plain = json!({ "membership": "join" });
        let bot = Some("@whatsappbot:example.com");
        assert!(looks_like_ghost("@whatsapp_46700000001:example.com", bot, &plain));
        assert!(!looks_like_ghost("@whatsappbot:example.com", bot, &plain));
        assert!(!looks_like_ghost("@bob:example.com", bot, &plain));
        assert!(!looks_like_ghost("@whatsapp_1:other.example", bot, &plain));
        assert!(!looks_like_ghost("@whatsapp_1:example.com", None, &plain));
        let marked = json!({ "membership": "join", "com.beeper.bridge.remote_id": "x" });
        assert!(looks_like_ghost("@sh-anna:example.com", Some("@signalbridge:example.com"), &marked));
    }
}
