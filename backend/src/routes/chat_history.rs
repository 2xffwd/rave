//! Personal history only. Never leave a Matrix room or redact an event.
use std::sync::Arc;

use axum::{Extension, Json};
use rusqlite::{Connection, OptionalExtension, params};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::auth::session::SessionState;
use crate::db::{self, pool::DbPoolManager};
use crate::error::AppError;
use crate::realtime::events::{EventBus, MailEvent};
use crate::matrix::bridges::{BridgeLogins, LoginError};
use crate::matrix::{self, history, index};

fn remember(conn: &Connection, identity: &str, account: &str, rooms: &mut [Value]) -> Result<(), String> {
    if remember_rooms(conn, identity, account, rooms, false)? {
        let tx = db::write_tx(conn).map_err(|e| e.to_string())?;
        remember_rooms(&tx, identity, account, rooms, true)?;
        tx.commit().map_err(|e| e.to_string())?;
    }
    Ok(())
}

fn remember_rooms(conn: &Connection, identity: &str, account: &str, rooms: &mut [Value], write: bool) -> Result<bool, String> {
    let mut changed = false;
    for room in rooms {
        if room.is_null() || room["bridge_room"].is_string() { continue; }
        // A portal receiver is authoritative. The only currently active login
        // on a network is not enough to identify an old conversation.
        let receiver = if account == "external" { identity } else { room["history_receiver"].as_str().unwrap_or_default() };
        let id = room["id"].as_str().unwrap_or_default();
        let latest = room["ts"].as_i64().unwrap_or_default();
        let name = room["name"].as_str().unwrap_or(id);
        let network = room["network"].as_str().unwrap_or("matrix");
        let shared = room["is_group"].as_bool().unwrap_or(true);
        let event = room["last"]["event_id"].as_str();
        let mut cutoff = 0;
        let mut position: (Option<String>, Option<String>, Option<String>) = (None, None, None);
        let existing = conn.query_row(
            "SELECT id,cutoff,active,anchor,page_from,page_anchor,
                (name,network,receiver,shared,latest) != (?3,?4,?5,?6,?7),
                EXISTS(SELECT 1 FROM chat_history_events WHERE identity=?1 AND room=?2 AND event=?8 AND verified=1)
             FROM chat_history WHERE identity=?1 AND room=?2",
            params![identity,id,name,network,receiver,shared,latest,event],
            |r| Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?, r.get::<_, bool>(2)?,
                (r.get(3)?, r.get(4)?, r.get(5)?), r.get::<_, bool>(6)?, r.get::<_, bool>(7)?)),
        ).optional().map_err(|e| e.to_string())?;
        if let Some((key, through, active, saved_position, different, visible)) = existing {
            if through > 0 && !visible {
                *room = Value::Null;
                continue;
            }
            if active {
                changed |= different;
                if different && write {
                    conn.execute("UPDATE chat_history SET name=?1,network=?2,receiver=?3,shared=?4,latest=?5 WHERE id=?6",
                        params![name,network,receiver,shared,latest,key]).map_err(|e| e.to_string())?;
                }
                room["history_id"] = json!(key);
                continue;
            }
            // A delayed retry using an old selection cannot remove new events.
            cutoff = through;
            position = saved_position;
            if write {
                conn.execute("DELETE FROM chat_history WHERE id=?", [key]).map_err(|e| e.to_string())?;
            }
        }
        changed = true;
        if write {
            conn.execute("INSERT INTO chat_history(identity,account,room,name,network,receiver,shared,latest,cutoff,anchor,page_from,page_anchor)
                VALUES (?,?,?,?,?,?,?,?,?,?,?,?)", params![identity,account,id,name,network,receiver,shared,latest,cutoff,position.0,position.1,position.2])
                .map_err(|e| e.to_string())?;
            room["history_id"] = json!(conn.last_insert_rowid());
        }
    }
    Ok(changed)
}

pub(crate) async fn observe(user: &str, identity: String, account: &'static str, mut rooms: Vec<Value>) -> Result<Vec<Value>, AppError> {
    if rooms.is_empty() { return Ok(rooms); }
    let db = index::history_db().map_err(AppError::InternalError)?;
    db::pool::with_user_db(db, user, move |conn| {
        remember(conn, &identity, account, &mut rooms)?;
        rooms.retain(|r| !r.is_null());
        for room in &mut rooms {
            if let Some(obj) = room.as_object_mut() { obj.remove("history_receiver"); }
        }
        Ok(rooms)
    }).await.map_err(AppError::InternalError)
}

pub async fn list(
    Extension(session): Extension<SessionState>,
    Extension(pool): Extension<Arc<DbPoolManager>>,
) -> Result<Json<Value>, AppError> {
    history_list(session, pool, None).await
}

struct Target {
    identity: String,
    network: String,
    login: String,
}

pub async fn preview(
    Extension(session): Extension<SessionState>,
    Extension(pool): Extension<Arc<DbPoolManager>>,
    axum::extract::Path((id, login)): axum::extract::Path<(String, String)>,
) -> Result<Json<Value>, AppError> {
    let (bridges, identity) = super::chat::bridge_ctx(&session.user_hash).await?;
    let target = preview_target(bridges, &id, identity, login).await?;
    history_list(session, pool, Some(target)).await
}

/// The login being disconnected, checked against the bridge's whoami for
/// this Matrix user: an unknown bridge or a login that is not the user's is
/// a 404; a bridge that fails answers as the logout next to it does.
async fn preview_target(bridges: &BridgeLogins, id: &str, identity: String, login: String) -> Result<Target, AppError> {
    let prov = bridges.provisioner(id).ok_or_else(|| AppError::NotFound("No such bridge".into()))?;
    let who = prov.whoami(&identity).await.map_err(|e| super::chat::login_error(LoginError::Bridge(e)))?;
    if login.is_empty() || !who["logins"].as_array().is_some_and(|ls| ls.iter().any(|l| l["id"].as_str() == Some(login.as_str()))) {
        return Err(AppError::NotFound("No such login".into()));
    }
    let network = matrix::rooms::canonical_network(who["network"]["network_id"].as_str().unwrap_or(id)).to_owned();
    Ok(Target { identity, network, login })
}

/// Refreshing the joined rooms first: a preview for one login must not
/// answer from a stale list, the full list may (it says so in the log).
fn refreshed(result: Result<(), AppError>, scoped: bool) -> Result<(), AppError> {
    match result {
        Ok(()) | Err(AppError::NotFound(_)) => Ok(()),
        Err(error) if scoped => Err(error),
        Err(error) => {
            tracing::warn!(%error, "Chat history: could not refresh joined rooms");
            Ok(())
        }
    }
}

async fn history_list(session: SessionState, pool: Arc<DbPoolManager>, target: Option<Target>) -> Result<Json<Value>, AppError> {
    // Refresh even if the user opened Settings before opening the chat tab.
    if matrix::global().is_some() {
        refreshed(super::chat::rooms(Extension(session.clone())).await.map(drop), target.is_some())?;
    }
    // Upgrades can encounter portals that were already left. Recover their
    // metadata when the SDK still knows them, without joining or importing.
    if let Some(manager) = matrix::global() {
        for c in manager.all(&session.user_hash).await {
            let Some(identity) = c.client.user_id() else { continue };
            let left: Vec<_> = c.client.rooms().into_iter().filter(|r| r.state() == matrix_sdk::RoomState::Left).collect();
            let metadata = futures::future::join_all(left.iter().map(|r| c.meta.left_bridge_history(r))).await;
            if let Err(error) = observe(&session.user_hash, identity.to_string(), c.account.as_str(), metadata.into_iter().flatten().collect()).await {
                tracing::warn!(%error, "Chat history: could not refresh left rooms");
            }
        }
    }
    let rooms = db::pool::with_user_db(&pool, &session.user_hash, move |conn| list_rooms(conn, target.as_ref())).await.map_err(AppError::InternalError)?;
    Ok(Json(json!({"rooms": rooms})))
}

fn list_rooms(conn: &Connection, target: Option<&Target>) -> Result<Vec<Value>, String> {
    let mut stmt = conn.prepare("SELECT id,name,network,receiver,shared FROM chat_history
        WHERE active=1 AND (?1 IS NULL OR (account='main' AND identity=?1 AND network=?2 AND receiver IN ('',?3)))
        ORDER BY network,receiver,name COLLATE NOCASE,id").map_err(|e| e.to_string())?;
    let scope = params![target.map(|t| &t.identity), target.map(|t| &t.network), target.map(|t| &t.login)];
    stmt.query_map(scope, |r| {
        let mut room = json!({"history_id": r.get::<_,i64>(0)?, "name": r.get::<_,String>(1)?,
            "network": r.get::<_,String>(2)?, "receiver": r.get::<_,String>(3)?, "shared": r.get::<_,bool>(4)?});
        if target.is_some() { room["matched"] = json!(room["receiver"] != ""); }
        Ok(room)
    })
        .map_err(|e| e.to_string())?.collect::<Result<Vec<_>,_>>().map_err(|e| e.to_string())
}

#[derive(Deserialize)]
pub struct Selection {
    ids: Vec<i64>,
}

async fn remove_one(pool: &DbPoolManager, user: &str, id: i64) -> Result<Option<String>, String> {
    let (account, identity, room_id, active): (String, String, String, bool) = db::pool::with_user_db(pool, user, move |conn| {
        conn.query_row("SELECT account,identity,room,active FROM chat_history WHERE id=?", [id],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?))).map_err(|e| e.to_string())
    }).await?;
    if !active { return Ok(None) }
    let matrix_account = if account == "external" { matrix::Account::External } else { matrix::Account::Main };
    let client = match matrix::global() {
        Some(manager) => manager.get_account(user, matrix_account).await,
        None => None,
    }.filter(|client| client.client.user_id().is_some_and(|user| user.as_str() == identity))
        .ok_or("Matrix account unavailable; retry after reconnecting")?;
    let room_id = <&matrix_sdk::ruma::RoomId>::try_from(room_id.as_str()).map_err(|e| e.to_string())?;
    // Nothing new can arrive in a room the account is not in (a portal it
    // has left, which sync may not have reported yet): it is hidden without
    // stops. After a rejoin, the first refresh stores stops at that point.
    let anchor = match client.client.get_room(room_id) {
        Some(room) if room.state() == matrix_sdk::RoomState::Joined => history::anchor(&room).await?,
        _ => None,
    };
    // Taken after the stops are read (up to PAGE_LIMIT requests), so index
    // writes and scans of the account do not wait for the homeserver. What
    // arrives meanwhile comes after the stops: new, as if it came after the
    // removal; a scan that writes after the removal is refused (its cutoff
    // changed, history::scan_write).
    let guard = index::history_lock(user, &account).await;
    let owner = user.to_owned();
    let room = db::pool::with_user_db(pool, user, move |conn| {
        let _guard = guard;
        let tx = db::write_tx(conn).map_err(|e| e.to_string())?;
        let Some(room) = clear(&tx, id, &account, matrix::now_ms() as i64, anchor.as_deref())? else { return Ok(None) };
        // A failed index write rolls back the selection so it remains retryable.
        index::remove_room_index(&owner, &account, &room)?;
        tx.commit().map_err(|e| e.to_string())?;
        Ok(Some(room))
    }).await?;
    if let Some(room) = &room {
        history::removed();
        // Its cached page (#101) would be filtered out anyway: drop it.
        client.pages.forget(room).await;
    }
    Ok(room)
}

fn clear(conn: &Connection, id: i64, account: &str, now: i64, anchor: Option<&str>) -> Result<Option<String>, String> {
    let cleared: Option<(String, String)> = conn.query_row(
        "UPDATE chat_history SET cutoff=?,cursor=NULL,anchor=?,page_from=NULL,page_end=NULL,page_anchor=NULL,active=0,name='',receiver=''
         WHERE id=? AND account=? AND active=1 RETURNING identity,room",
        params![now,anchor,id,account], |r| Ok((r.get(0)?,r.get(1)?))).optional().map_err(|e| e.to_string())?;
    let Some((identity, room)) = cleared else { return Ok(None) };
    conn.execute("DELETE FROM chat_history_events WHERE identity=? AND room=?", [&identity,&room]).map_err(|e| e.to_string())?;
    super::chat_actions::clear_room_history(conn, &room)?;
    db::chat_index::clear_history(conn, account, &room)?;
    Ok(Some(room))
}

pub async fn remove(
    Extension(session): Extension<SessionState>,
    Extension(pool): Extension<Arc<DbPoolManager>>,
    Extension(bus): Extension<Arc<EventBus>>,
    Json(mut b): Json<Selection>,
) -> Result<Json<Value>, AppError> {
    b.ids.sort_unstable();
    b.ids.dedup();
    if b.ids.is_empty() || b.ids.len() > 100 {
        return Err(AppError::BadRequest("Select 1 to 100 conversations".into()));
    }
    let mut failed = Vec::new();
    for id in b.ids {
        match remove_one(&pool, &session.user_hash, id).await {
            Ok(Some(room)) => {
                pool.stats().bump(&session.user_hash, crate::internal_stats::Key::ChatRoomsRemoved);
                bus.publish(&session.user_hash, MailEvent::ChatRoomGone { room }).await;
            }
            Ok(None) => {}
            Err(error) => {
                tracing::warn!(%error, "Chat history: could not remove a conversation");
                failed.push(id);
            }
        }
    }
    Ok(Json(json!({"failed": failed})))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preview_scopes_history_and_marks_unknown_receivers() {
        let conn = crate::db::pool::open_test_db();
        let target = Target { identity: "@alice:example.com".into(), network: "signal".into(), login: "alice".into() };
        for (i, receiver) in ["alice", "", "bob", "alice", "alice"].iter().enumerate() {
            let mut room = summary(100, "$event");
            room["id"] = json!(format!("!{i}:example.com"));
            room["history_receiver"] = json!(receiver);
            if i == 3 { room["network"] = json!("telegram"); }
            let identity = if i == 4 { "@bob:example.com" } else { &target.identity };
            remember(&conn, identity, "main", &mut [room]).unwrap();
        }
        let mut external = summary(100, "$event");
        external["id"] = json!("!external:example.com");
        remember(&conn, &target.identity, "external", &mut [external]).unwrap();
        assert_eq!(list_rooms(&conn, None).unwrap().len(), 6);
        let rooms = list_rooms(&conn, Some(&target)).unwrap();
        assert_eq!(rooms.len(), 2);
        assert_eq!(rooms[0]["matched"], json!(false));
        assert_eq!(rooms[1]["matched"], json!(true));
    }

    #[tokio::test]
    async fn preview_takes_only_the_users_own_login_on_that_bridge() {
        use crate::matrix::bridges::{parse_bridges, tests as mock};
        let url = mock::mock(Arc::new(mock::Mock::default())).await;
        let (bridges, _rx) = BridgeLogins::new(parse_bridges(&mock::bridges_json(&url)).unwrap()).unwrap();
        let target = |id: &'static str, identity: &'static str, login: &'static str| {
            let bridges = bridges.clone();
            async move { preview_target(&bridges, id, identity.into(), login.into()).await }
        };
        let own = target("whatsapp", mock::ALICE, "46700000000").await.unwrap();
        assert_eq!((own.identity.as_str(), own.network.as_str(), own.login.as_str()), (mock::ALICE, "whatsapp", "46700000000"));
        // Not in this user's whoami (someone else's login, or gone), no login,
        // or a bridge this server does not run.
        for (id, login) in [("whatsapp", "46700000001"), ("whatsapp", ""), ("signal", "46700000000")] {
            let error = target(id, mock::ALICE, login).await.err().unwrap();
            assert_eq!(error.status_code(), axum::http::StatusCode::NOT_FOUND, "{id}/{login}");
        }
        // The bridge refuses the user: as the logout does, a 400 with its code.
        let refused = target("whatsapp", "@bob:chat.example.com", "46700000000").await.err().unwrap();
        assert_eq!((refused.status_code(), refused.error_code()), (axum::http::StatusCode::BAD_REQUEST, "CHAT_BRIDGE_FAILED"));
        // A bridge that does not answer is a bad gateway, as for the logout.
        let (down, _rx) = BridgeLogins::new(parse_bridges(&mock::bridges_json("http://127.0.0.1:9")).unwrap()).unwrap();
        let error = preview_target(&down, "whatsapp", mock::ALICE.into(), "46700000000".into()).await.err().unwrap();
        assert_eq!((error.status_code(), error.error_code()), (axum::http::StatusCode::BAD_GATEWAY, "CHAT_BRIDGE_FAILED"));
    }

    #[test]
    fn a_failed_refresh_fails_the_preview_but_not_the_full_list() {
        let failed = || Err(AppError::InternalError("homeserver down".into()));
        assert_eq!(refreshed(failed(), true).err().unwrap().status_code(), axum::http::StatusCode::INTERNAL_SERVER_ERROR);
        assert!(refreshed(failed(), false).is_ok());
        assert!(refreshed(Err(AppError::NotFound("Matrix is not connected".into())), true).is_ok());
        assert!(refreshed(Ok(()), true).is_ok());
    }

    fn summary(ts: i64, event: &str) -> Value {
        json!({"id": "!r:example.com", "name": "Team", "network": "signal", "is_group": true,
            "logins": ["signal:alice"], "ts": ts, "last": {"event_id": event}})
    }

    #[test]
    fn chat_history_is_private_and_new_messages_do_not_restore_old_history() {
        let conn = crate::db::pool::open_test_db();
        let alice = "@alice:example.com";
        let mut rooms = [summary(9_000, "$before")];
        remember(&conn, alice, "main", &mut rooms).unwrap();
        let id = rooms[0]["history_id"].as_i64().unwrap();
        let receiver: String = conn.query_row("SELECT receiver FROM chat_history", [], |r| r.get(0)).unwrap();
        assert!(receiver.is_empty()); // The only login left is not a reliable match.
        assert_eq!(clear(&conn, id, "main", 20, Some("$before")).unwrap().as_deref(), Some("!r:example.com"));
        assert!(clear(&conn, id, "main", 30, None).unwrap().is_none());
        remember(&conn, alice, "main", &mut rooms).unwrap();
        assert!(rooms[0].is_null());
        let mut other = [summary(9_000, "$before")];
        remember(&conn, "@bob:example.com", "external", &mut other).unwrap();
        assert!(!other[0].is_null());
        conn.execute("INSERT INTO chat_history_events(identity,room,event,observed_at) VALUES (?,?,'$after',21)",
            [alice,"!r:example.com"]).unwrap();
        let mut new = [summary(3, "$after")];
        remember(&conn, alice, "main", &mut new).unwrap();
        assert_ne!(new[0]["history_id"], id);
        assert!(clear(&conn, id, "main", 40, Some("$before")).unwrap().is_none());
        let cutoff: i64 = conn.query_row("SELECT cutoff FROM chat_history WHERE identity=?", [alice], |r| r.get(0)).unwrap();
        assert_eq!(cutoff, 20);
    }

    #[test]
    fn chat_history_keeps_other_rooms_and_clears_only_selected_index_state() {
        let conn = crate::db::pool::open_test_db();
        let mut rooms = [summary(10, "$one"), summary(15, "$two")];
        rooms[1]["id"] = json!("!other:example.com");
        rooms[1]["history_receiver"] = json!("bob");
        remember(&conn, "@alice:example.com", "main", &mut rooms).unwrap();
        db::chat_index::add_rooms(&conn, "main", &[("!r:example.com".into(), 10), ("!other:example.com".into(), 15)]).unwrap();
        db::chat_index::add_utd(&conn, "main", "!r:example.com", "$old", "key", 0).unwrap();
        clear(&conn, rooms[0]["history_id"].as_i64().unwrap(), "main", 20, None).unwrap();
        db::chat_index::page_read(&conn, "main", "!r:example.com", Some("old-page"), 1, false, 1).unwrap();
        assert_eq!(db::chat_index::next_room(&conn, "main").unwrap(), Some(("!other:example.com".into(), None)));
        assert_eq!(db::chat_index::progress(&conn, &["main"]).unwrap().pending_decrypt, 0);
        assert_eq!(conn.query_row("SELECT receiver FROM chat_history WHERE cutoff=0", [], |r| r.get::<_,String>(0)).unwrap(), "bob");
    }
    #[test]
    fn unchanged_room_metadata_can_be_read_without_a_write_transaction() {
        let conn = db::pool::open_test_db();
        let mut rooms = [summary(10, "$one")];
        remember(&conn, "@alice:example.com", "main", &mut rooms).unwrap();
        let id = rooms[0]["history_id"].clone();
        conn.execute_batch("PRAGMA query_only=ON").unwrap();
        let mut same = [summary(10, "$one")];
        remember(&conn, "@alice:example.com", "main", &mut same).unwrap();
        assert_eq!(same[0]["history_id"], id);
    }

}
