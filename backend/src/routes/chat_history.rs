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
    // Refresh even if the user opened Settings before opening the chat tab.
    if matrix::global().is_some() {
        match super::chat::rooms(Extension(session.clone())).await {
            Ok(_) | Err(AppError::NotFound(_)) => {}
            Err(error) => tracing::warn!(%error, "Chat history: could not refresh joined rooms"),
        }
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
    let rooms = db::pool::with_user_db(&pool, &session.user_hash, |conn| {
        let mut stmt = conn.prepare("SELECT id,name,network,receiver,shared FROM chat_history
            WHERE active=1 ORDER BY network,receiver,name COLLATE NOCASE,id").map_err(|e| e.to_string())?;
        stmt.query_map([], |r| Ok(json!({"history_id": r.get::<_,i64>(0)?, "name": r.get::<_,String>(1)?,
            "network": r.get::<_,String>(2)?, "receiver": r.get::<_,String>(3)?, "shared": r.get::<_,bool>(4)?})))
            .map_err(|e| e.to_string())?.collect::<Result<Vec<_>,_>>().map_err(|e| e.to_string())
    }).await.map_err(AppError::InternalError)?;
    Ok(Json(json!({"rooms": rooms})))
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
