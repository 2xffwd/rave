//! A personal history removal is a position in the homeserver's room
//! stream. Event timestamps describe when a message was sent, which can be
//! very different from when a bridge adds it to the room.

use std::collections::{HashMap, HashSet};
use std::time::Duration;

use matrix_sdk::{Client, Room, room::MessagesOptions};
use rusqlite::{Connection, OptionalExtension, params};

use crate::db;
use super::index;

const PAGE_LIMIT: usize = 4;
/// Most refreshes find a few new events or none: keep the first page small.
const FIRST_PAGE: u32 = 20;
/// The newest few events at a removal or scan. Any of them stops the next
/// scan, so one that the homeserver stops returning (its sender is ignored,
/// or it was purged) does not leave the room without a stop.
const ANCHORS: usize = 3;
/// A scan that has gone this far back (over several refreshes, each at
/// most [`PAGE_LIMIT`] pages) without reaching a stop ends there and shows
/// what it read: after a long time away a busy room can hold that much that
/// is new, and showing it is better than hiding it all.
#[cfg(not(test))]
const SCAN_LIMIT: i64 = 50_000;
#[cfg(test)]
const SCAN_LIMIT: i64 = 1_000;
/// How many refreshes the deliveries of a cleared room wait for: about
/// 10 000 events. A longer scan goes on in the 30 s sweep, and those
/// messages are shown when it is done, without notifications.
const VERIFY_REFRESHES: usize = 10_000 / (100 * PAGE_LIMIT) + 2;
const REQUEST_TIMEOUT: Duration = Duration::from_secs(5);

#[derive(Default)]
pub struct Visibility {
    pub events: HashSet<String>,
    pub latest: Option<String>,
}

pub fn visible(history: Option<&Visibility>, event: Option<&str>) -> bool {
    history.is_none_or(|h| event.is_some_and(|id| h.events.contains(id)))
}

pub async fn rooms(user: &str, client: &Client, room: Option<String>) -> Result<HashMap<String, Visibility>, String> {
    let identity = client.user_id().ok_or("Chat identity unavailable")?.to_string();
    db::pool::with_user_db(index::history_db()?, user, move |conn| read_rooms(conn, &identity, room.as_deref(), None)).await
}

pub async fn for_events(user: &str, client: &Client, events: Vec<String>) -> Result<HashMap<String, Visibility>, String> {
    let identity = client.user_id().ok_or("Chat identity unavailable")?.to_string();
    let events = serde_json::to_string(&events).map_err(|e| e.to_string())?;
    db::pool::with_user_db(index::history_db()?, user, move |conn| read_rooms(conn, &identity, None, Some(&events))).await
}

pub(super) async fn cleared_rooms(user: &str, client: &Client) -> Result<HashSet<String>, String> {
    let identity = client.user_id().ok_or("Chat identity unavailable")?.to_string();
    cleared_with_db(index::history_db()?, user, identity).await
}

async fn cleared_with_db(db: &db::pool::DbPoolManager, user: &str, identity: String) -> Result<HashSet<String>, String> {
    db::pool::with_user_db(db, user, move |conn| {
        let mut stmt = conn.prepare("SELECT room FROM chat_history WHERE identity=? AND cutoff>0").map_err(|e| e.to_string())?;
        stmt.query_map([identity], |row| row.get(0)).map_err(|e| e.to_string())?
            .collect::<Result<HashSet<_>,_>>().map_err(|e| e.to_string())
    }).await
}

fn read_rooms(conn: &Connection, identity: &str, room: Option<&str>, events: Option<&str>) -> Result<HashMap<String, Visibility>, String> {
    let mut rooms = HashMap::<String, Visibility>::new();
    if let Some(events) = events {
        let mut stmt = conn.prepare(
            "SELECT h.room,e.event FROM chat_history h LEFT JOIN chat_history_events e
             ON e.identity=h.identity AND e.room=h.room AND e.verified=1
             AND e.event IN (SELECT value FROM json_each(?2))
             WHERE h.identity=?1 AND h.cutoff>0"
        ).map_err(|e| e.to_string())?;
        let mut rows = stmt.query(params![identity, events]).map_err(|e| e.to_string())?;
        while let Some(row) = rows.next().map_err(|e| e.to_string())? {
            let id = row.get::<_, String>(0).map_err(|e| e.to_string())?;
            let visibility = rooms.entry(id).or_default();
            if let Some(event) = row.get::<_, Option<String>>(1).map_err(|e| e.to_string())? {
                visibility.events.insert(event);
            }
        }
    } else {
        let mut stmt = conn.prepare(
            "SELECT h.room,(SELECT e.event FROM chat_history_events e WHERE e.identity=h.identity
               AND e.room=h.room AND e.verified=1 AND e.preview_ts IS NOT NULL
               ORDER BY e.preview_ts DESC,e.position DESC LIMIT 1)
             FROM chat_history h WHERE h.identity=?1 AND h.cutoff>0 AND (?2 IS NULL OR h.room=?2)"
        ).map_err(|e| e.to_string())?;
        let mut rows = stmt.query(params![identity, room]).map_err(|e| e.to_string())?;
        while let Some(row) = rows.next().map_err(|e| e.to_string())? {
            let id = row.get::<_, String>(0).map_err(|e| e.to_string())?;
            let latest: Option<String> = row.get(1).map_err(|e| e.to_string())?;
            rooms.insert(id, Visibility { events: latest.iter().cloned().collect(), latest });
        }
    }
    Ok(rooms)
}

/// Capture the events in the room at the position being removed: the
/// newest [`ANCHORS`], including state and encrypted events, as stops.
///
/// Page back from the live end of the room (`/messages` without `from`), not
/// from a `/sync` token: Synapse caches identical `/sync` responses (two
/// minutes by default), so a token read that way can be older than events
/// the user has already seen.
///
/// `None` when the homeserver returns no events: the account is no longer in
/// the room, even if sync has not said so yet.
pub async fn anchor(room: &Room) -> Result<Option<String>, String> {
    let mut stops = Vec::new();
    let mut from = None;
    for _ in 0..PAGE_LIMIT {
        let page = backward(room, from.as_deref(), ANCHORS as u32).await.map_err(|e| e.message)?;
        stops.extend(page.chunk.iter().filter_map(|event| event.event_id()).map(|id| id.to_string()));
        if stops.len() >= ANCHORS { break }
        let Some(next) = page.end.filter(|next| Some(next) != from.as_ref()) else { break };
        from = Some(next);
    }
    if stops.is_empty() { return Ok(None) }
    stops.truncate(ANCHORS);
    serde_json::to_string(&stops).map(Some).map_err(|e| e.to_string())
}

/// How far back the first refresh after a rejoin looks for the join.
const JOIN_PAGES: usize = 10;

/// Stops for a room removed while the account was not in it, taken at the
/// first refresh after it is back in: its own latest join, so whatever
/// arrived after the rejoin counts as new (also the message that triggered
/// this refresh). A join that only changed the display name or avatar does
/// not count. Not found within [`JOIN_PAGES`] pages: the newest events, as
/// at a removal, which hides everything up to now.
///
/// `None` when the homeserver returns no events, or the account's newest
/// membership is not a join: it is not in the room, even if sync has not
/// said so yet.
async fn join_anchor(room: &Room) -> Result<Option<String>, String> {
    let own = room.own_user_id().as_str();
    let mut newest = Vec::new();
    let mut from = None;
    for _ in 0..JOIN_PAGES {
        let page = backward(room, from.as_deref(), 100).await.map_err(|e| e.message)?;
        for ev in &page.chunk {
            let Some(id) = ev.event_id() else { continue };
            if newest.len() < ANCHORS { newest.push(id.to_string()) }
            let Ok(raw) = ev.raw().deserialize_as::<serde_json::Value>() else { continue };
            if raw["type"] != "m.room.member" || raw["state_key"].as_str() != Some(own) { continue }
            if raw["content"]["membership"] != "join" { return Ok(None) }
            if raw["unsigned"]["prev_content"]["membership"] != "join" {
                return serde_json::to_string(&[id.as_str()]).map(Some).map_err(|e| e.to_string());
            }
        }
        let Some(next) = page.end.filter(|next| Some(next) != from.as_ref()) else { break };
        from = Some(next);
    }
    if newest.is_empty() { return Ok(None) }
    serde_json::to_string(&newest).map(Some).map_err(|e| e.to_string())
}

/// The stored stops: a JSON list, or a single event ID from before the list.
fn stops(saved: &str) -> Vec<String> {
    serde_json::from_str(saved).unwrap_or_else(|_| vec![saved.to_owned()])
}

/// A page that could not be read.
struct PageError {
    /// The homeserver refused the `from` token (its format changed in an
    /// upgrade, its database was restored, or the room was purged).
    bad_token: bool,
    message: String,
}

/// Page back from `from`, or from the live end of the room.
async fn backward(room: &Room, from: Option<&str>, limit: u32) -> Result<matrix_sdk::room::Messages, PageError> {
    use matrix_sdk::ruma::api::error::ErrorKind;
    let mut request = MessagesOptions::backward();
    request.from = from.map(str::to_owned);
    request.limit = limit.into();
    match super::timing::homeserver("messages", tokio::time::timeout(REQUEST_TIMEOUT, room.messages(request))).await {
        Err(_) => Err(PageError { bad_token: false, message: "Timed out reading chat history".into() }),
        Ok(Err(e)) => Err(PageError {
            bad_token: from.is_some()
                && matches!(e.client_api_error_kind(), Some(ErrorKind::InvalidParam | ErrorKind::BadJson | ErrorKind::NotFound | ErrorKind::Unrecognized)),
            message: e.to_string(),
        }),
        Ok(Ok(page)) => Ok(page),
    }
}

struct Position {
    anchor: Option<String>,
    pending: Option<String>,
    page_anchor: Option<String>,
    observed_at: Option<u64>,
    /// When the history was removed; a new removal changes it.
    cutoff: i64,
}

async fn position(db: &db::pool::DbPoolManager, user: &str, identity: &str, room: &str, event: Option<&str>) -> Result<Option<Position>, String> {
    let (identity, room, event) = (identity.to_owned(), room.to_owned(), event.map(str::to_owned));
    db::pool::with_user_db(db, user, move |conn| {
        conn.query_row(
            "SELECT anchor,page_from,page_anchor,
             (SELECT e.observed_at FROM chat_history_events e WHERE
              e.identity=h.identity AND e.room=h.room AND e.event=?3 AND e.verified=1)
             ,cutoff FROM chat_history h WHERE identity=?1 AND room=?2 AND cutoff>0",
            params![identity, room, event], |r| Ok(Position {
                anchor: r.get(0)?,
                pending: r.get(1)?,
                page_anchor: r.get(2)?,
                observed_at: r.get(3)?,
                cutoff: r.get(4)?,
            }),
        ).optional().map_err(|e| e.to_string())
    }).await
}

type HistoryEvent = (String, Option<i64>, u8);

struct Scan {
    /// The newest events of this scan, newest first.
    newest: Vec<String>,
}

impl Scan {
    fn saved(saved: Option<&str>) -> Self {
        Scan { newest: saved.map(stops).unwrap_or_default() }
    }
    fn json(&self) -> Option<String> {
        (!self.newest.is_empty()).then(|| serde_json::to_string(&self.newest).unwrap_or_default())
    }
    fn see(&mut self, event: &str) {
        if self.newest.len() < ANCHORS { self.newest.push(event.to_owned()) }
    }
    /// The stops for the next scan: this scan's newest events, then the
    /// stops it reached, which come right before them. The newest of them
    /// arrived after the removal, so older stops can go.
    fn anchors(&self, stops: &[String]) -> String {
        if self.newest.is_empty() { return serde_json::to_string(stops).unwrap_or_default() }
        serde_json::to_string(&self.with(stops, ANCHORS)).unwrap_or_default()
    }
    fn with(&self, stops: &[String], limit: usize) -> Vec<String> {
        let mut anchors = self.newest.clone();
        for stop in stops {
            if anchors.len() < limit && !anchors.contains(stop) { anchors.push(stop.clone()) }
        }
        anchors
    }
}

/// Store a page of a scan. Returns the number of events the unfinished scan
/// holds so far.
fn record_page(
    conn: &Connection, identity: &str, room: &str, events: &[HistoryEvent], scan: &Scan, stops: &[String], next: Option<&str>,
) -> Result<i64, String> {
    db::write_atomic(conn, |tx| {
        {
            let mut insert = tx.prepare("INSERT OR IGNORE INTO chat_history_events(identity,room,event,preview_ts,observed_at,indexable,verified)
                VALUES (?,?,?,?,?,?,0)").map_err(|e| e.to_string())?;
            for (event, preview, indexable) in events {
                insert.execute(params![identity, room, event, preview, super::now_ms(), indexable]).map_err(|e| e.to_string())?;
            }
        }
        let mut pending = 0;
        if let Some(next) = next {
            tx.execute("UPDATE chat_history SET page_from=?1,page_anchor=?2 WHERE identity=?3 AND room=?4",
                params![next,scan.json(),identity,room]).map_err(|e| e.to_string())?;
            pending = tx.query_row("SELECT COUNT(*) FROM chat_history_events WHERE identity=? AND room=? AND verified=0",
                [identity,room], |r| r.get(0)).map_err(|e| e.to_string())?;
        } else {
            tx.execute("UPDATE chat_history_events SET verified=1 WHERE identity=? AND room=? AND verified=0",
                [identity,room]).map_err(|e| e.to_string())?;
            tx.execute("UPDATE chat_history SET anchor=?1,page_from=NULL,page_anchor=NULL
                WHERE identity=?2 AND room=?3", params![scan.anchors(stops),identity,room]).map_err(|e| e.to_string())?;
        }
        Ok(pending)
    })
}

/// Forget an unfinished scan: its position and the events it read.
fn discard_scan(conn: &Connection, identity: &str, room: &str) -> Result<(), String> {
    db::write_atomic(conn, |tx| {
        tx.execute("DELETE FROM chat_history_events WHERE identity=? AND room=? AND verified=0", [identity,room])
            .map_err(|e| e.to_string())?;
        tx.execute("UPDATE chat_history SET page_from=NULL,page_anchor=NULL WHERE identity=? AND room=?", [identity,room])
            .map_err(|e| e.to_string())?;
        Ok(())
    })
}

/// The scan limit was reached before a stop: what the scan read is shown.
/// Its newest events are added to the stops, and the old ones stay, in case
/// they come back (an ignored sender) above the removed history.
fn accept_scan(conn: &Connection, identity: &str, room: &str, scan: &Scan, stops: &[String]) -> Result<(), String> {
    db::write_atomic(conn, |tx| {
        tx.execute("UPDATE chat_history_events SET verified=1 WHERE identity=? AND room=? AND verified=0", [identity,room])
            .map_err(|e| e.to_string())?;
        let anchors = serde_json::to_string(&scan.with(stops, 4 * ANCHORS)).map_err(|e| e.to_string())?;
        tx.execute("UPDATE chat_history SET anchor=?1,page_from=NULL,page_anchor=NULL WHERE identity=?2 AND room=?3",
            params![anchors,identity,room]).map_err(|e| e.to_string())?;
        Ok(())
    })
}

/// No stop was found: the homeserver no longer returns those events (their
/// sender is ignored, or they were purged).
/// Nothing in this scan can be shown to come after the removal, so it is
/// discarded, and the scan's newest events are added to the stops. That
/// hides everything up to now. The old stops stay: an ignored sender's
/// events, older ones from before the removal included, come back when the
/// sender is no longer ignored, and the scan must stop above them again.
fn reanchor(conn: &Connection, identity: &str, room: &str, scan: &Scan, stops: &[String]) -> Result<(), String> {
    db::write_atomic(conn, |tx| {
        tx.execute("DELETE FROM chat_history_events WHERE identity=? AND room=? AND verified=0", [identity,room])
            .map_err(|e| e.to_string())?;
        let anchors = serde_json::to_string(&scan.with(stops, 4 * ANCHORS)).map_err(|e| e.to_string())?;
        tx.execute("UPDATE chat_history SET anchor=?1,page_from=NULL,page_anchor=NULL WHERE identity=?2 AND room=?3",
            params![anchors,identity,room]).map_err(|e| e.to_string())?;
        Ok(())
    })
}

/// The room a scan writes for, and the removal it started under.
struct ScanRoom<'a> {
    db: &'a db::pool::DbPoolManager,
    user: &'a str,
    account: &'a str,
    identity: &'a str,
    room: &'a str,
    cutoff: i64,
}

/// Write a step of a scan, under the account's history lock (index writes
/// and removals take it too) but only for as long as the write takes; the
/// paging before it runs without it. Nothing is written, and `None`
/// returned, when the room's history was removed again since the scan read
/// its position (`cutoff` changed): that removal's stops apply instead.
async fn scan_write<T: Send + 'static>(
    at: &ScanRoom<'_>, f: impl FnOnce(&Connection, &str, &str) -> Result<T, String> + Send + 'static,
) -> Result<Option<T>, String> {
    let _guard = index::history_lock(at.user, at.account).await;
    let (identity, room, cutoff) = (at.identity.to_owned(), at.room.to_owned(), at.cutoff);
    db::pool::with_user_db(at.db, at.user, move |conn| db::write_atomic(conn, |tx| {
        let same = tx.query_row("SELECT 1 FROM chat_history WHERE identity=? AND room=? AND cutoff=?",
            params![identity, room, cutoff], |_| Ok(())).optional().map_err(|e| e.to_string())?.is_some();
        if !same { return Ok(None) }
        f(tx, &identity, &room).map(Some)
    })).await
}

/// One scan of a room at a time (the indexer, the deliveries, the sweep and
/// the timeline all refresh), held across its network requests.
async fn scan_lock(user: &str, account: &str, room: &str) -> tokio::sync::OwnedMutexGuard<()> {
    static SCANS: std::sync::LazyLock<std::sync::Mutex<HashMap<String, std::sync::Arc<tokio::sync::Mutex<()>>>>> =
        std::sync::LazyLock::new(Default::default);
    let lock = {
        let mut scans = SCANS.lock().unwrap_or_else(|e| e.into_inner());
        if scans.len() > 1_000 { scans.retain(|_, lock| std::sync::Arc::strong_count(lock) > 1) }
        scans.entry(format!("{user}|{account}|{room}")).or_default().clone()
    };
    lock.lock_owned().await
}

pub async fn refresh(user: &str, room: &Room, account: &str, event: Option<&str>) -> Result<bool, String> {
    refresh_with_db(index::history_db()?, user, room, account, event).await
}

async fn refresh_with_db(db: &db::pool::DbPoolManager, user: &str, room: &Room, account: &str, event: Option<&str>) -> Result<bool, String> {
    let identity = room.own_user_id().as_str();
    let id = room.room_id().as_str();
    if position(db, user, identity, id, event).await?.is_none_or(|p| p.observed_at.is_some()) {
        return Ok(true);
    }
    // Nothing new can arrive in a room the account is not in.
    if room.state() != matrix_sdk::RoomState::Joined { return Ok(event.is_none()) }
    let _scan = scan_lock(user, account, id).await;
    let Some(saved) = position(db, user, identity, id, event).await? else { return Ok(true) };
    if saved.observed_at.is_some() { return Ok(true) }
    let at = ScanRoom { db, user, account, identity, room: id, cutoff: saved.cutoff };
    let mut stop = match saved.anchor {
        Some(saved) => stops(&saved),
        // Removed while the account was not in the room, or by an earlier
        // version: everything up to its rejoin stays hidden.
        None => {
            // Not in the room by what the homeserver returns: sync has not
            // reported the leave yet. Not done, so the sweep tries again and
            // takes stops after a rejoin.
            let Some(saved) = join_anchor(room).await? else { return Ok(false) };
            let (owner, acct, saved_for_db) = (user.to_owned(), account.to_owned(), saved.clone());
            let written = scan_write(&at, move |conn, identity, room| {
                conn.execute("UPDATE chat_history SET anchor=? WHERE identity=? AND room=?",
                    params![saved_for_db,identity,room]).map_err(|e| e.to_string())?;
                // Discard documents previously indexed with an unverified
                // boundary (a failure rolls the anchor back, to retry).
                index::remove_room_index(&owner, &acct, room)
            }).await?;
            if written.is_none() { return Ok(false) }
            stops(&saved)
        }
    };
    // A scan starts at the live end of the room and goes back to the anchor.
    // An unfinished one continues from where it stopped, and covers only
    // what was in the room when it began: once it is complete, scan again
    // from the live end, so that a complete refresh covers every event sync
    // has delivered so far ([`Deliveries::verify`]).
    let mut follow_pending = saved.pending.is_some();
    let mut from = saved.pending;
    let mut scan = Scan::saved(saved.page_anchor.as_deref());
    for _ in 0..PAGE_LIMIT {
        let page = match backward(room, from.as_deref(), if from.is_none() { FIRST_PAGE } else { 100 }).await {
            Ok(page) => page,
            Err(e) if e.bad_token => {
                // An unfinished scan's position the homeserver no longer
                // takes: drop it, and what it had read, and scan again from
                // the live end (as the index does with a refused token).
                tracing::info!(user = %super::short(user), error = %e.message, "Chat: history scan position refused; scanning again from the live end");
                if scan_write(&at, discard_scan).await?.is_none() { return Ok(false) }
                follow_pending = false;
                from = None;
                scan = Scan { newest: Vec::new() };
                continue;
            }
            Err(e) => return Err(e.message),
        };
        // The newest event is still the anchor: nothing new since the last scan.
        if from.is_none() && page.chunk.iter().find_map(|ev| ev.event_id()).is_some_and(|id| stop.iter().any(|s| s == id.as_str())) {
            return Ok(event.is_none());
        }
        let mut reached = false;
        let mut events = Vec::new();
        for ev in &page.chunk {
            let Some(id) = ev.event_id() else { continue };
            if stop.iter().any(|s| s == id.as_str()) {
                reached = true;
                break;
            }
            scan.see(id.as_str());
            let Ok(raw) = ev.raw().deserialize_as::<serde_json::Value>() else { continue };
            if raw.get("state_key").is_some() { continue }
            let preview = super::rooms::event_shown(&raw, ev.kind.is_utd()).and_then(|_| raw["origin_server_ts"].as_i64());
            let indexable = match raw["type"].as_str() {
                Some("m.room.message") if raw["content"]["m.relates_to"]["rel_type"] == "m.replace" => 2,
                Some("m.room.redaction") => 3,
                Some("m.room.message" | "m.room.encrypted") => 1,
                _ => 0,
            };
            events.push((id.to_string(), preview, indexable));
        }
        let next = if reached { None } else { page.end.filter(|next| Some(next) != from.as_ref()) };
        if !reached && next.is_none() {
            return restart(&at, scan, &stop, event).await;
        }
        events.reverse();
        let (next_for_db, scan_for_db, stop_for_db) = (next.clone(), Scan { newest: scan.newest.clone() }, stop.clone());
        let Some(pending) = scan_write(&at, move |conn, identity, room| {
            record_page(conn, identity, room, &events, &scan_for_db, &stop_for_db, next_for_db.as_deref())
        }).await? else { return Ok(false) };
        let complete = match next {
            Some(next) if pending < SCAN_LIMIT => {
                from = Some(next);
                false
            }
            Some(_) => {
                tracing::warn!(user = %super::short(user), room = %id, events = pending,
                    "Chat: removed history stop not reached within the scan limit; showing what the scan read");
                let (scan, stop) = (Scan { newest: scan.newest.clone() }, stop.clone());
                scan_write(&at, move |conn, identity, room| accept_scan(conn, identity, room, &scan, &stop))
                    .await?.is_some()
            }
            None => true,
        };
        if complete {
            let covered = match event {
                None => !follow_pending,
                Some(_) => position(db, user, identity, id, event).await?.is_some_and(|p| p.observed_at.is_some()),
            };
            if covered { return Ok(true) }
            if !follow_pending { return Ok(false) }
            // Events may have arrived after the scan that was being continued
            // began: scan again from the live end.
            follow_pending = false;
            stop = stops(&scan.anchors(&stop));
            from = None;
            scan = Scan { newest: Vec::new() };
        }
    }
    Ok(false)
}

async fn restart(at: &ScanRoom<'_>, scan: Scan, stops: &[String], event: Option<&str>) -> Result<bool, String> {
    tracing::warn!(user = %super::short(at.user), "Chat: removed history stop not found; hiding the room's history up to now");
    let stops = stops.to_vec();
    let written = scan_write(at, move |conn, identity, room| reanchor(conn, identity, room, &scan, &stops)).await?;
    // The event that started this refresh is part of what is now hidden.
    Ok(written.is_some() && event.is_none())
}

/// Once history is removed, the index works through verified event IDs.
/// A reconnect or index rebuild has no reason to page the removed history.
pub(super) fn finish_backfill(conn: &Connection, identity: &str, account: &str) -> Result<(), String> {
    conn.execute("UPDATE chat_index_rooms SET done=1,token=NULL,synced_ts=last_ts
        WHERE account=?1 AND (done=0 OR synced_ts!=last_ts)
        AND room_id IN (SELECT room FROM chat_history WHERE identity=?2 AND cutoff>0)",
        params![account, identity]).map(|_| ()).map_err(|e| e.to_string())
}

pub(super) fn pending_index(
    conn: &Connection, identity: &str, account: &str,
) -> Result<Option<(String, Vec<String>)>, String> {
    let room: Option<String> = conn.query_row(
        "SELECT e.room FROM chat_history_events e JOIN chat_index_rooms r ON r.account=?2 AND r.room_id=e.room
         JOIN chat_history h ON h.identity=e.identity AND h.room=e.room
         WHERE e.identity=?1 AND e.verified=1 AND e.indexable>0 AND e.indexed=0 AND (e.indexable=1 OR h.page_from IS NULL)
         ORDER BY e.position LIMIT 1",
        params![identity, account], |r| r.get(0),
    ).optional().map_err(|e| e.to_string())?;
    let Some(room) = room else { return Ok(None) };
    let mut stmt = conn.prepare("SELECT e.event FROM chat_history_events e JOIN chat_history h ON h.identity=e.identity AND h.room=e.room
        WHERE e.identity=?1 AND e.room=?2 AND e.verified=1 AND e.indexable>0 AND e.indexed=0 AND (e.indexable=1 OR h.page_from IS NULL)
        ORDER BY e.indexable,e.position LIMIT 50").map_err(|e| e.to_string())?;
    let events = stmt.query_map(params![identity,room], |r| r.get(0)).map_err(|e| e.to_string())?
        .collect::<Result<Vec<_>,_>>().map_err(|e| e.to_string())?;
    Ok(Some((room, events)))
}

pub(super) fn mark_indexed(conn: &Connection, identity: &str, events: &[String]) -> Result<(), String> {
    if events.is_empty() { return Ok(()) }
    let events = serde_json::to_string(events).map_err(|e| e.to_string())?;
    conn.execute("UPDATE chat_history_events SET indexed=1 WHERE identity=?1 AND indexed=0 AND indexable>0
        AND event IN (SELECT value FROM json_each(?2))", params![identity, events]).map(|_| ()).map_err(|e| e.to_string())
}

pub(super) fn reset_index(conn: &Connection, identity: &str) -> Result<(), String> {
    conn.execute("UPDATE chat_history_events SET indexed=0 WHERE identity=? AND indexable>0 AND indexed=1", [identity])
        .map(|_| ()).map_err(|e| e.to_string())
}

pub(super) type Delivery = futures::future::BoxFuture<'static, ()>;

/// A cleared room's deliveries waiting for its verification, and how many
/// more were dropped.
type Waiting = (Room, Vec<Delivery>, usize);

/// The most deliveries (four per message) that wait for one cleared room's
/// verification; more in one round are dropped.
#[cfg(not(test))]
const MAX_WAITING: usize = 4_000;
#[cfg(test)]
const MAX_WAITING: usize = 2_000;

/// Counts removals, so cached lists of cleared rooms know to read again.
static REMOVALS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// Call after a removal is committed.
pub fn removed() {
    REMOVALS.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
}

/// The database the deliveries of cleared rooms are verified against.
pub(super) type HistoryDb = fn() -> Result<&'static db::pool::DbPoolManager, String>;

/// Live deliveries (WebSocket, notifications, mention pushes, webhooks) for
/// cleared rooms, kept off the SDK's sync loop and grouped per room. The
/// worker verifies a room once, with one scan from the live end that covers
/// every event sync has delivered so far, then runs everything waiting for
/// that room. Nothing is dropped when a catch-up sync brings a burst.
pub(super) struct Deliveries {
    db: HistoryDb,
    /// The cleared rooms, as of a [`REMOVALS`] count.
    cleared: tokio::sync::Mutex<Option<(u64, HashSet<String>)>>,
    /// Per room: the room, its deliveries, and how many were dropped.
    waiting: std::sync::Mutex<HashMap<String, Waiting>>,
    ready: tokio::sync::mpsc::UnboundedSender<String>,
}

impl Deliveries {
    pub(super) fn spawn(user: String, account: &'static str, db: HistoryDb) -> (std::sync::Arc<Self>, tokio::task::JoinHandle<()>) {
        let (ready, mut rooms) = tokio::sync::mpsc::unbounded_channel::<String>();
        let deliveries = std::sync::Arc::new(Deliveries { db, cleared: Default::default(), waiting: Default::default(), ready });
        let this = deliveries.clone();
        let task = tokio::spawn(async move {
            while let Some(id) = rooms.recv().await {
                let Some((room, jobs, _)) = this.waiting.lock().unwrap_or_else(|e| e.into_inner()).remove(&id) else { continue };
                this.verify(&user, &room, account).await;
                for job in jobs { job.await }
            }
        });
        (deliveries, task)
    }

    fn push(&self, room: Room, job: Delivery) {
        let id = room.room_id().to_string();
        let mut waiting = self.waiting.lock().unwrap_or_else(|e| e.into_inner());
        let entry = waiting.entry(id.clone()).or_insert_with(|| (room, Vec::new(), 0));
        if entry.1.len() >= MAX_WAITING {
            // The messages still show once verified; only their deliveries go.
            if entry.2 == 0 {
                tracing::warn!(room = %id, "Chat: too many deliveries waiting for a cleared room; dropping the rest of this round");
            }
            entry.2 += 1;
            return;
        }
        entry.1.push(job);
        if entry.1.len() == 1 { let _ = self.ready.send(id); }
    }

    /// Scan the room until the scan is complete. A long scan continues over
    /// several refreshes, at most [`VERIFY_REFRESHES`] here.
    async fn verify(&self, user: &str, room: &Room, account: &str) {
        let db = match (self.db)() {
            Ok(db) => db,
            Err(error) => return tracing::warn!(%error, "Chat: could not verify live history"),
        };
        for _ in 0..VERIFY_REFRESHES {
            match refresh_with_db(db, user, room, account, None).await {
                Ok(true) => return,
                Ok(false) => {}
                Err(error) => return tracing::warn!(user = %super::short(user), %error, "Chat: could not verify live history"),
            }
        }
    }

    /// Run a delivery: straight away for an ordinary room, after the room's
    /// history is verified for a cleared one.
    pub(super) async fn dispatch<F>(&self, user: String, room: Room, job: impl FnOnce(String, Room) -> F)
    where F: std::future::Future<Output = ()> + Send + 'static {
        match self.is_cleared(&user, &room).await {
            Ok(false) => job(user, room).await,
            Ok(true) => self.push(room.clone(), Box::pin(job(user, room))),
            Err(error) => tracing::warn!(%error, "Chat: could not check whether delivery needs history verification"),
        }
    }

    /// Every handler asks for every message: read the cleared rooms again
    /// only after a removal.
    async fn is_cleared(&self, user: &str, room: &Room) -> Result<bool, String> {
        let removals = REMOVALS.load(std::sync::atomic::Ordering::SeqCst);
        let mut cache = self.cleared.lock().await;
        if cache.as_ref().is_none_or(|(seen, _)| *seen != removals) {
            let rooms = cleared_with_db((self.db)()?, user, room.own_user_id().to_string()).await?;
            *cache = Some((removals, rooms));
        }
        Ok(cache.as_ref().is_some_and(|(_, rooms)| rooms.contains(room.room_id().as_str())))
    }
}

pub async fn known(user: &str, room: &Room, event: &str) -> Result<bool, String> {
    Ok(position(index::history_db()?, user, room.own_user_id().as_str(), room.room_id().as_str(), Some(event)).await?
        .is_none_or(|p| p.observed_at.is_some()))
}

/// Preserve the startup notification gate for ordinary rooms. For a cleared
/// room use the time the event was verified, even when its sender clock is
/// old. [`Deliveries`] verifies a cleared room before its deliveries run.
pub(super) async fn live(user: &str, room: &Room, event: &str, sent_at: u64, started_at: u64) -> bool {
    let decision = match index::history_db() {
        Ok(db) => live_with_db(db, user, room, event, sent_at, started_at).await,
        Err(error) => Err(error),
    };
    decision.unwrap_or_else(|error| {
        tracing::warn!(user = %super::short(user), %error, "Chat: could not verify live history");
        false
    })
}

async fn live_with_db(
    db: &db::pool::DbPoolManager, user: &str, room: &Room, event: &str, sent_at: u64, started_at: u64,
) -> Result<bool, String> {
    let Some(p) = position(db, user, room.own_user_id().as_str(), room.room_id().as_str(), Some(event)).await? else {
        return Ok(sent_at >= started_at);
    };
    // Not verified: from before the removal, or the room was cleared after
    // this delivery was dispatched (the indexer still picks the event up).
    Ok(p.observed_at.is_some_and(|observed| observed >= started_at))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc, atomic::{AtomicUsize, Ordering}};
    use axum::{Json, Router, extract::Query, response::IntoResponse, routing::get};
    use futures::FutureExt;
    use serde_json::json;
    use matrix_sdk::ruma::{room_id, user_id};

    type Timeline = Arc<std::sync::Mutex<Vec<serde_json::Value>>>;

    const ALICE: &str = "@alice:example.com";

    fn message(id: &str, ts: u64) -> serde_json::Value {
        json!({"type":"m.room.message","event_id":id,"room_id":"!room:example.com","sender":"@bob:example.com",
            "origin_server_ts":ts,"content":{"msgtype":"m.text","body":id}})
    }

    struct Homeserver {
        client: Client,
        timeline: Timeline,
        /// Events the homeserver leaves out, as for an ignored sender.
        hidden: Arc<std::sync::Mutex<HashSet<String>>>,
        requests: Arc<AtomicUsize>,
        server: tokio::task::JoinHandle<()>,
    }

    impl Drop for Homeserver {
        fn drop(&mut self) { self.server.abort() }
    }

    /// A homeserver whose `/messages` pages back through `timeline` (oldest
    /// first); `from` is `t<n>`, the index above the next event to return.
    async fn homeserver(membership: &'static str) -> Homeserver {
        let room_id = room_id!("!room:example.com");
        let timeline: Timeline = Default::default();
        let hidden: Arc<std::sync::Mutex<HashSet<String>>> = Default::default();
        let requests = Arc::new(AtomicUsize::new(0));
        let (events, count, filtered) = (timeline.clone(), requests.clone(), hidden.clone());
        let member = json!({"type":"m.room.member","state_key":ALICE,"sender":ALICE,"event_id":"$member",
            "origin_server_ts":1,"content":{"membership":membership}});
        let rooms = match membership {
            "join" => json!({"join":{(room_id.as_str()):{"state":{"events":[member]}}}}),
            _ => json!({"leave":{(room_id.as_str()):{"timeline":{"events":[member]}}}}),
        };
        let app = Router::new()
            .route("/_matrix/client/versions", get(|| async { Json(json!({"versions":["v1.11"]})) }))
            .route("/_matrix/client/v3/sync", get(move || {
                let rooms = rooms.clone();
                async move { Json(json!({"next_batch":"sdk","rooms":rooms})) }
            }))
            .route("/_matrix/client/v3/rooms/{room}/messages", get(move |Query(q): Query<HashMap<String,String>>| {
                let (events, count, filtered) = (events.clone(), count.clone(), filtered.clone());
                async move {
                    count.fetch_add(1, Ordering::SeqCst);
                    assert_eq!(q["dir"], "b");
                    assert!(!q.contains_key("to"));
                    let filtered = filtered.lock().unwrap();
                    let events: Vec<_> = events.lock().unwrap().iter()
                        .filter(|ev| !filtered.contains(ev["event_id"].as_str().unwrap())).cloned().collect();
                    let high = match q.get("from").map(|from| from.strip_prefix('t').and_then(|n| n.parse().ok())) {
                        None => events.len(),
                        Some(Some(high)) => high,
                        Some(None) => return (axum::http::StatusCode::BAD_REQUEST,
                            Json(json!({"errcode":"M_INVALID_PARAM","error":"Invalid from token"}))).into_response(),
                    };
                    let low = high.saturating_sub(q["limit"].parse().unwrap());
                    let chunk: Vec<_> = events[low..high].iter().rev().cloned().collect();
                    match low {
                        0 => Json(json!({"start":format!("t{high}"),"chunk":chunk})).into_response(),
                        _ => Json(json!({"start":format!("t{high}"),"end":format!("t{low}"),"chunk":chunk})).into_response(),
                    }
                }
            }));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        let client = Client::builder().homeserver_url(&url).build().await.unwrap();
        client.restore_session(matrix_sdk::authentication::matrix::MatrixSession {
            meta: matrix_sdk::SessionMeta { user_id: user_id!("@alice:example.com").to_owned(), device_id: "TEST".into() },
            tokens: matrix_sdk::SessionTokens { access_token: "test".into(), refresh_token: None },
        }).await.unwrap();
        client.sync_once(matrix_sdk::config::SyncSettings::default()).await.unwrap();
        Homeserver { client, timeline, hidden, requests, server }
    }

    impl Homeserver {
        fn room(&self) -> Room { self.client.get_room(room_id!("!room:example.com")).unwrap() }
        fn send(&self, events: impl IntoIterator<Item = serde_json::Value>) { self.timeline.lock().unwrap().extend(events) }
        fn hide(&self, events: &[&str]) { self.hidden.lock().unwrap().extend(events.iter().map(|id| id.to_string())) }
    }

    fn user_db(user: &str) -> (tempfile::TempDir, db::pool::DbPoolManager) {
        let temp = tempfile::tempdir().unwrap();
        let data = temp.path().to_str().unwrap();
        crate::auth::user_data::provision_user_data(data, user).unwrap();
        let db = db::pool::DbPoolManager::new(data.into(), 1, Duration::from_secs(60), 1);
        (temp, db)
    }

    async fn remove(db: &db::pool::DbPoolManager, user: &str, anchor: Option<String>) {
        db::pool::with_user_db(db, user, move |conn| {
            conn.execute("INSERT INTO chat_history(identity,account,room,name,network,receiver,shared,latest,cutoff,anchor,active)
                VALUES (?,'main','!room:example.com','','matrix','',1,0,10,?,0)", params![ALICE,anchor])
                .map(|_| ()).map_err(|e| e.to_string())
        }).await.unwrap();
    }

    async fn shown(db: &db::pool::DbPoolManager, user: &str, events: &[&str]) -> Vec<String> {
        let events = serde_json::to_string(events).unwrap();
        let rooms = db::pool::with_user_db(db, user, move |conn| read_rooms(conn, ALICE, None, Some(&events))).await.unwrap();
        let mut shown: Vec<_> = rooms["!room:example.com"].events.iter().cloned().collect();
        shown.sort();
        shown
    }

    #[tokio::test]
    async fn anchor_follows_the_live_end_of_the_room() {
        // Synapse answers an identical /sync request from a cache for two
        // minutes (caches.sync_response_cache_duration), so a stream token
        // read twice can be the same stale one and miss $m1 here. The mock
        // cannot reproduce that cache: it checks that the anchor comes from
        // the live end of /messages, which is not cached.
        let hs = homeserver("join").await;
        hs.send([message("$m0", 1)]);
        assert_eq!(stops(&anchor(&hs.room()).await.unwrap().unwrap()), ["$m0"]);
        hs.send([message("$m1", 2)]);
        assert_eq!(stops(&anchor(&hs.room()).await.unwrap().unwrap()), ["$m1", "$m0"]);
    }

    #[tokio::test]
    async fn history_position_hides_future_dated_events_and_accepts_late_arrivals() {
        const USER: &str = "position-test";
        let (_temp, db) = user_db(USER);
        let hs = homeserver("join").await;
        let room = hs.room();
        hs.send([message("$older", 1), message("$future", 9000)]);
        let stop = anchor(&room).await.unwrap().unwrap();
        assert_eq!(stops(&stop), ["$future", "$older"]);
        remove(&db, USER, Some(stop)).await;

        // Nothing new: one small request, nothing shown.
        let before = hs.requests.load(Ordering::SeqCst);
        assert!(refresh_with_db(&db, USER, &room, "main", None).await.unwrap());
        assert_eq!(hs.requests.load(Ordering::SeqCst), before + 1);

        hs.send([message("$late", 2)]);
        assert!(refresh_with_db(&db, USER, &room, "main", Some("$late")).await.unwrap());
        assert!(live_with_db(&db, USER, &room, "$late", 2, 10).await.unwrap());
        assert!(!refresh_with_db(&db, USER, &room, "main", Some("$future")).await.unwrap());
        assert!(!live_with_db(&db, USER, &room, "$future", 9000, 10).await.unwrap());
        let rooms = db::pool::with_user_db(&db, USER, |conn| read_rooms(conn, ALICE, None, None)).await.unwrap();
        let history = rooms.get("!room:example.com").unwrap();
        assert!(visible(Some(history), Some("$late")));
        assert!(!visible(Some(history), Some("$future")));
        assert!(!visible(Some(history), Some("$older")));
        assert_eq!(history.latest.as_deref(), Some("$late"));

        // The second scan stops at the first one's newest event.
        hs.send([message("$next", 3)]);
        assert!(refresh_with_db(&db, USER, &room, "main", Some("$next")).await.unwrap());
        assert_eq!(shown(&db, USER, &["$older", "$future", "$late", "$next"]).await, ["$late", "$next"]);
    }

    #[tokio::test]
    async fn history_stops_at_an_older_anchor_or_starts_again_when_none_is_returned() {
        const USER: &str = "ignored-test";
        let (_temp, db) = user_db(USER);
        let hs = homeserver("join").await;
        let room = hs.room();
        hs.send((0..5).map(|i| message(&format!("$old{i}"), i)));
        let saved = anchor(&room).await.unwrap().unwrap();
        assert_eq!(stops(&saved), ["$old4", "$old3", "$old2"]);
        remove(&db, USER, Some(saved)).await;

        // The newest anchor's sender is ignored: the next anchor stops the scan.
        hs.hide(&["$old4"]);
        hs.send([message("$new0", 10)]);
        assert!(refresh_with_db(&db, USER, &room, "main", Some("$new0")).await.unwrap());
        assert_eq!(shown(&db, USER, &["$old0", "$old2", "$old3", "$new0"]).await, ["$new0"]);

        // No stop is returned any more, and the newest event is hidden too
        // (all from an ignored sender): nothing is shown, and the scan's
        // newest events are added to the stops.
        hs.hide(&["$new0", "$old3", "$old2", "$new1"]);
        hs.send([message("$new1", 11)]);
        assert!(refresh_with_db(&db, USER, &room, "main", None).await.unwrap());
        let before = hs.requests.load(Ordering::SeqCst);
        assert!(refresh_with_db(&db, USER, &room, "main", None).await.unwrap());
        assert_eq!(hs.requests.load(Ordering::SeqCst), before + 1, "no paging back to the room start again");
        assert_eq!(shown(&db, USER, &["$old0", "$old1", "$new0", "$new1"]).await, ["$new0"]);

        // The sender is no longer ignored: the old stops end the scan above
        // the removed events that come back.
        hs.hidden.lock().unwrap().clear();
        hs.send([message("$new2", 12)]);
        assert!(refresh_with_db(&db, USER, &room, "main", Some("$new2")).await.unwrap());
        let all = ["$old0", "$old1", "$old2", "$old3", "$old4", "$new0", "$new1", "$new2"];
        assert_eq!(shown(&db, USER, &all).await, ["$new0", "$new1", "$new2"]);
    }

    #[tokio::test]
    async fn a_room_removed_after_leaving_it_stays_hidden_without_paging() {
        const USER: &str = "left-test";
        let (_temp, db) = user_db(USER);
        let hs = homeserver("leave").await;
        let room = hs.room();
        assert_eq!(room.state(), matrix_sdk::RoomState::Left);
        hs.send([message("$old", 1)]);
        remove(&db, USER, None).await;
        assert!(refresh_with_db(&db, USER, &room, "main", None).await.unwrap());
        assert!(!refresh_with_db(&db, USER, &room, "main", Some("$old")).await.unwrap());
        assert_eq!(hs.requests.load(Ordering::SeqCst), 0);
        // Continuwuity returns no events once the user has left, which is
        // also how a removal finds out before sync says so.
        hs.hide(&["$old"]);
        assert!(anchor(&room).await.unwrap().is_none());
        assert!(shown(&db, USER, &["$old"]).await.is_empty());
        let rooms = db::pool::with_user_db(&db, USER, |conn| read_rooms(conn, ALICE, None, None)).await.unwrap();
        assert!(rooms["!room:example.com"].latest.is_none());
    }

    #[tokio::test]
    async fn a_burst_in_a_cleared_room_is_verified_once_and_delivered_in_full() {
        const USER: &str = "burst-test";
        static DB: std::sync::OnceLock<db::pool::DbPoolManager> = std::sync::OnceLock::new();
        let (temp, pool) = user_db(USER);
        std::mem::forget(temp);
        let db = DB.get_or_init(|| pool);
        let hs = homeserver("join").await;
        let room = hs.room();
        hs.send([message("$old", 1)]);
        let (deliveries, task) = Deliveries::spawn(USER.into(), "main", || Ok(DB.get().unwrap()));
        assert!(!deliveries.is_cleared(USER, &room).await.unwrap());
        remove(db, USER, Some(anchor(&room).await.unwrap().unwrap())).await;
        removed();
        assert!(deliveries.is_cleared(USER, &room).await.unwrap());
        let delivered = Arc::new(AtomicUsize::new(0));
        let ids: Vec<String> = (0..300).map(|i| format!("$new{i}")).collect();
        hs.send(ids.iter().enumerate().map(|(i, id)| message(id, 10 + i as u64)));
        let before = hs.requests.load(Ordering::SeqCst);
        // Keep the worker busy, as with a slow scan while sync carries on:
        // four handlers per event, as many as a catch-up sync delivers.
        let busy = index::history_lock(USER, "main").await;
        for id in ids.iter().chain([&"$old".to_owned()]) {
            for _ in 0..4 {
                let (delivered, id) = (delivered.clone(), id.clone());
                deliveries.dispatch(USER.into(), room.clone(), |user, room| async move {
                    if live_with_db(DB.get().unwrap(), &user, &room, &id, 0, 0).await.unwrap() {
                        delivered.fetch_add(1, Ordering::SeqCst);
                    }
                }).await;
            }
        }
        drop(busy);
        tokio::time::timeout(Duration::from_secs(10), async {
            while delivered.load(Ordering::SeqCst) < 1200 || !deliveries.waiting.lock().unwrap().is_empty() {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        }).await.unwrap();
        tokio::time::sleep(Duration::from_millis(50)).await;
        assert_eq!(delivered.load(Ordering::SeqCst), 1200, "every new event to all four handlers, none for $old");
        let requests = hs.requests.load(Ordering::SeqCst) - before;
        assert!(requests <= 6, "one scan per round of waiting deliveries, not one per delivery: {requests}");
        task.abort();
    }

    #[tokio::test]
    async fn the_deliveries_waiting_for_a_room_are_bounded() {
        const USER: &str = "bounded-test";
        static DB: std::sync::OnceLock<db::pool::DbPoolManager> = std::sync::OnceLock::new();
        let (temp, pool) = user_db(USER);
        std::mem::forget(temp);
        DB.get_or_init(|| pool);
        let hs = homeserver("join").await;
        let (deliveries, task) = Deliveries::spawn(USER.into(), "main", || Ok(DB.get().unwrap()));
        task.abort();
        let ran = Arc::new(AtomicUsize::new(0));
        for _ in 0..MAX_WAITING + 500 {
            let ran = ran.clone();
            deliveries.push(hs.room(), Box::pin(async move { ran.fetch_add(1, Ordering::SeqCst); }));
        }
        let (_, jobs, dropped) = deliveries.waiting.lock().unwrap().remove("!room:example.com").unwrap();
        assert_eq!((jobs.len(), dropped), (MAX_WAITING, 500));
        for job in jobs { job.await }
        assert_eq!(ran.load(Ordering::SeqCst), MAX_WAITING);
    }

    #[tokio::test]
    async fn a_scan_pages_without_the_history_lock_and_yields_to_a_new_removal() {
        const USER: &str = "lock-test";
        static DB: std::sync::OnceLock<db::pool::DbPoolManager> = std::sync::OnceLock::new();
        let (temp, pool) = user_db(USER);
        std::mem::forget(temp);
        let db = DB.get_or_init(|| pool);
        let hs = homeserver("join").await;
        let room = hs.room();
        hs.send((0..5).map(|i| message(&format!("$old{i}"), i)));
        remove(db, USER, Some(anchor(&room).await.unwrap().unwrap())).await;
        hs.send((0..50).map(|i| message(&format!("$new{i}"), 100 + i)));
        // An index write (or a removal) holds the account's lock: the scan
        // still reads the homeserver meanwhile, and writes once it is free.
        let busy = index::history_lock(USER, "main").await;
        let before = hs.requests.load(Ordering::SeqCst);
        let scan = tokio::spawn({
            let room = room.clone();
            async move { refresh_with_db(DB.get().unwrap(), USER, &room, "main", None).await.unwrap() }
        });
        tokio::time::timeout(Duration::from_secs(5), async {
            while hs.requests.load(Ordering::SeqCst) == before { tokio::time::sleep(Duration::from_millis(5)).await }
        }).await.expect("paged while the lock was held");
        assert!(shown(db, USER, &["$new49"]).await.is_empty(), "nothing written while the lock is held");
        // The history is removed again before the scan writes: its page is
        // not stored, the new removal's stops apply.
        db::pool::with_user_db(db, USER, |conn| {
            conn.execute("UPDATE chat_history SET cutoff=20,anchor='[\"$new49\"]',page_from=NULL,page_anchor=NULL", [])
                .map(|_| ()).map_err(|e| e.to_string())
        }).await.unwrap();
        drop(busy);
        assert!(!scan.await.unwrap());
        assert!(shown(db, USER, &["$new0", "$new49"]).await.is_empty());
        let anchor: String = db::pool::with_user_db(db, USER, |conn| {
            conn.query_row("SELECT anchor FROM chat_history", [], |r| r.get(0)).map_err(|e| e.to_string())
        }).await.unwrap();
        assert_eq!(stops(&anchor), ["$new49"]);
        hs.send([message("$next", 9000)]);
        assert!(refresh_with_db(db, USER, &room, "main", Some("$next")).await.unwrap());
        assert_eq!(shown(db, USER, &["$new0", "$new49", "$next"]).await, ["$next"]);
    }

    #[tokio::test]
    async fn history_scan_crosses_pages_back_to_the_anchor() {
        const USER: &str = "pages-test";
        let (_temp, db) = user_db(USER);
        let hs = homeserver("join").await;
        let room = hs.room();
        hs.send((0..250).map(|i| message(&format!("$old{i}"), i)));
        remove(&db, USER, Some(anchor(&room).await.unwrap().unwrap())).await;
        hs.send((0..130).map(|i| message(&format!("$new{i}"), 1000 + i)));
        assert!(refresh_with_db(&db, USER, &room, "main", Some("$new129")).await.unwrap());
        let ids: Vec<String> = (0..250).map(|i| format!("$old{i}")).chain((0..130).map(|i| format!("$new{i}"))).collect();
        let ids: Vec<&str> = ids.iter().map(String::as_str).collect();
        let shown = shown(&db, USER, &ids).await;
        assert_eq!(shown.len(), 130);
        assert!(shown.iter().all(|id| id.starts_with("$new")));
    }

    #[tokio::test]
    async fn a_continued_scan_is_followed_by_one_from_the_live_end() {
        // A scan left unfinished covers only what was in the room when it
        // began: a refresh that completes it must also take in what arrived
        // since, or the newest message's deliveries are dropped.
        const USER: &str = "continued-test";
        let (_temp, db) = user_db(USER);
        let hs = homeserver("join").await;
        let room = hs.room();
        hs.send((0..5).map(|i| message(&format!("$old{i}"), i)));
        remove(&db, USER, Some(anchor(&room).await.unwrap().unwrap())).await;
        hs.send((0..500).map(|i| message(&format!("$new{i}"), 100 + i)));
        assert!(!refresh_with_db(&db, USER, &room, "main", None).await.unwrap(), "more than one refresh's pages");
        hs.send([message("$last", 1000)]);
        let mut rounds = 0;
        while !refresh_with_db(&db, USER, &room, "main", None).await.unwrap() {
            rounds += 1;
            assert!(rounds < 5);
        }
        assert!(live_with_db(&db, USER, &room, "$last", 1000, 0).await.unwrap(), "verified when the refresh says it is complete");
        assert_eq!(shown(&db, USER, &["$old4", "$new0", "$new499", "$last"]).await, ["$last", "$new0", "$new499"]);
    }

    #[tokio::test]
    async fn a_refused_scan_position_starts_the_scan_again_from_the_live_end() {
        const USER: &str = "token-test";
        let (_temp, db) = user_db(USER);
        let hs = homeserver("join").await;
        let room = hs.room();
        hs.send((0..5).map(|i| message(&format!("$old{i}"), i)));
        remove(&db, USER, Some(anchor(&room).await.unwrap().unwrap())).await;
        hs.send((0..500).map(|i| message(&format!("$new{i}"), 100 + i)));
        assert!(!refresh_with_db(&db, USER, &room, "main", None).await.unwrap());
        // The homeserver no longer takes the stored position (an upgrade
        // that changed the token format): the room must not stay stuck.
        db::pool::with_user_db(&db, USER, |conn| {
            conn.execute("UPDATE chat_history SET page_from='s-old-format'", []).map(|_| ()).map_err(|e| e.to_string())
        }).await.unwrap();
        hs.send([message("$last", 1000)]);
        let mut rounds = 0;
        while !refresh_with_db(&db, USER, &room, "main", None).await.unwrap() {
            rounds += 1;
            assert!(rounds < 5);
        }
        assert_eq!(shown(&db, USER, &["$old4", "$new0", "$new499", "$last"]).await, ["$last", "$new0", "$new499"]);
        assert!(refresh_with_db(&db, USER, &room, "main", Some("$last")).await.unwrap());
    }

    fn member(id: &str, membership: &str, prev: Option<&str>) -> serde_json::Value {
        let mut ev = json!({"type":"m.room.member","event_id":id,"room_id":"!room:example.com","sender":ALICE,
            "state_key":ALICE,"origin_server_ts":5,"content":{"membership":membership,"displayname":"Alice"}});
        if let Some(prev) = prev { ev["unsigned"] = json!({"prev_content":{"membership":prev}}) }
        ev
    }

    #[tokio::test]
    async fn removed_while_left_then_rejoined_shows_what_came_after_the_rejoin() {
        const USER: &str = "rejoin-test";
        let (_temp, db) = user_db(USER);
        let hs = homeserver("join").await;
        let room = hs.room();
        hs.send([member("$join0", "join", None), message("$old0", 1), message("$old1", 2), member("$leave", "leave", Some("join"))]);
        remove(&db, USER, None).await;
        // Still out of the room by what the homeserver returns.
        assert!(!refresh_with_db(&db, USER, &room, "main", None).await.unwrap());
        // The bridge joins the account again; the first message arrives
        // with the rejoin, and starts the first refresh. A later display
        // name change is not the rejoin.
        hs.send([member("$join1", "join", Some("leave")), message("$new0", 10), member("$rename", "join", Some("join")), message("$new1", 11)]);
        assert!(refresh_with_db(&db, USER, &room, "main", Some("$new1")).await.unwrap());
        assert_eq!(shown(&db, USER, &["$old0", "$old1", "$new0", "$new1"]).await, ["$new0", "$new1"]);
    }

    #[tokio::test]
    async fn a_scan_past_the_limit_shows_what_it_read() {
        // After a long time away more is new than the scan limit (1 000 in
        // tests): the scan goes on over several refreshes, then shows what
        // it read instead of hiding it all.
        const USER: &str = "limit-test";
        let (_temp, db) = user_db(USER);
        let hs = homeserver("join").await;
        let room = hs.room();
        hs.send((0..5).map(|i| message(&format!("$old{i}"), i)));
        remove(&db, USER, Some(anchor(&room).await.unwrap().unwrap())).await;
        hs.send((0..1500).map(|i| message(&format!("$new{i}"), 100 + i)));
        let scans = || db::pool::with_user_db(&db, USER, |conn| db::chat_index::progress(conn, &["main"])).map(|p| p.unwrap().history_scans);
        let mut rounds = 0;
        while !refresh_with_db(&db, USER, &room, "main", None).await.unwrap() {
            rounds += 1;
            assert!(rounds < 10);
            assert_eq!(scans().await, 1, "an unfinished scan is in the search status");
        }
        assert!(rounds >= 2, "paged over several refreshes: {rounds}");
        assert_eq!(scans().await, 0);
        let ids: Vec<String> = (0..1500).map(|i| format!("$new{i}")).chain((0..5).map(|i| format!("$old{i}"))).collect();
        let ids: Vec<&str> = ids.iter().map(String::as_str).collect();
        let shown = shown(&db, USER, &ids).await;
        assert!(shown.len() >= SCAN_LIMIT as usize, "{}", shown.len());
        assert!(shown.contains(&"$new1499".to_owned()));
        assert!(shown.iter().all(|id| id.starts_with("$new")));
        // The next message is a short scan again, stopping at the new stops.
        hs.send([message("$next", 9000)]);
        let before = hs.requests.load(Ordering::SeqCst);
        assert!(refresh_with_db(&db, USER, &room, "main", Some("$next")).await.unwrap());
        assert_eq!(hs.requests.load(Ordering::SeqCst), before + 1);
    }

    #[test]
    fn provisional_events_stay_hidden_until_the_room_anchor_is_reached() {
        let conn = db::pool::open_test_db();
        let identity = "@alice:example.com";
        let room = "!room:example.com";
        conn.execute("INSERT INTO chat_history(identity,account,room,name,network,receiver,shared,latest,cutoff,anchor,active)
            VALUES (?,'main',?,'','matrix','',1,0,10,'$old',0)", params![identity,room]).unwrap();
        db::chat_index::clear_history(&conn, "main", room).unwrap();
        let scan = Scan { newest: vec!["$late".into()] };
        let stops = ["$old".to_owned()];
        assert_eq!(record_page(&conn, identity, room, &[("$late".into(), Some(2), 1)], &scan, &stops, Some("more")).unwrap(), 1);
        assert!(read_rooms(&conn, identity, None, None).unwrap()[room].latest.is_none());
        assert!(!visible(read_rooms(&conn, identity, None, Some(r#"["$late"]"#)).unwrap().get(room), Some("$late")));
        assert!(pending_index(&conn, identity, "main").unwrap().is_none());
        record_page(&conn, identity, room, &[], &scan, &stops, None).unwrap();
        let anchor: String = conn.query_row("SELECT anchor FROM chat_history", [], |r| r.get(0)).unwrap();
        assert_eq!(super::stops(&anchor), ["$late", "$old"]);
        assert_eq!(read_rooms(&conn, identity, None, None).unwrap()[room].latest.as_deref(), Some("$late"));
        assert_eq!(pending_index(&conn, identity, "main").unwrap(), Some((room.into(), vec!["$late".into()])));
    }

}
