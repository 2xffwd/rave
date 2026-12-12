//! Shared task boards in Matrix rooms (feature `matrix`; the format and the
//! projection: [`crate::tasks::shared`]; docs/tasks.md "Shared boards").
//!
//! One worker per running client ([`spawn`]) looks after the boards of that
//! account, one thing at a time, so a full read and live events never race:
//! - **Live events** of board rooms (a handler on every timeline event):
//!   the board, card and place events go into the projection (the user's
//!   own echoes confirm their changes); power levels and memberships update
//!   the user's role; a redaction of a held event, an event that replaced
//!   one Rave never saw, or a notice from someone whose changes did not come
//!   along, make the worker read the whole state again.
//! - **Full reads** (`GET /rooms/{id}/state`): when a board is joined or
//!   found, at start (one board after another), after a gap, and every six
//!   hours.
//! - **Sending** the outbox: state events at most [`SENDS_PER_SECOND`] per
//!   board, [`shared::SEND_BATCH`] at a time, notices (encrypted in an
//!   encrypted room) when due; rate limits and network trouble hold the
//!   board's changes back, a refusal undoes the change.
//! - **Sweeping**: board rooms joined elsewhere get a list, lists of rooms
//!   left (or that the user was removed from) carry on as lists of Rave's
//!   own, and the board rooms are the sliding sync's room subscriptions
//!   (more timeline per sync than the room list's one event).
//!
//! Board rooms are left out of the chat: [`is_board`].

use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex as StdMutex, OnceLock, Weak};
use std::time::{Duration, Instant};

use matrix_sdk::event_handler::RawEvent;
use matrix_sdk::ruma::api::client::room::create_room;
use matrix_sdk::ruma::api::client::state::{get_state_event_for_key, get_state_events};
use matrix_sdk::ruma::api::error::{ErrorKind, RetryAfter};
use matrix_sdk::ruma::events::room::power_levels::UserPowerLevel;
use matrix_sdk::ruma::events::{AnySyncTimelineEvent, StateEventType, TimelineEventType};
use matrix_sdk::ruma::serde::Raw;
use matrix_sdk::ruma::{OwnedRoomId, OwnedUserId};
use matrix_sdk::{Client, Room, RoomState};
use matrix_sdk_ui::sync_service::SyncService;
use serde_json::{json, Value};
use tokio::sync::{mpsc, Notify};

use super::{board_comments, Account};
use crate::db;
use crate::realtime::events::{EventBus, MailEvent};
use crate::tasks::comments;
use crate::tasks::shared::{self, StateEvent};

/// State events sent per board at most this often (§10: 5/s).
const SENDS_PER_SECOND: u64 = 5;
/// How long the worker sleeps with nothing due.
const IDLE: Duration = Duration::from_secs(30);
/// Rooms looked over (new boards, boards left, invites) this often.
const SWEEP: Duration = Duration::from_secs(60);
/// The first minute after the client starts, rooms are looked over this
/// often: rooms joined while Rave was not running (or before it knew
/// boards) come with the first syncs, without a live join to wake the
/// worker.
const SWEEP_AT_START: Duration = Duration::from_secs(5);
const START: Duration = Duration::from_secs(60);
/// The whole state read again this often.
const FULL_READ: Duration = Duration::from_secs(6 * 3600);
/// A read asked for waits this long for more reasons to come together.
const READ_SOON: Duration = Duration::from_secs(2);
/// Network trouble: sent again after this long.
const RETRY: Duration = Duration::from_secs(30);
/// A notice from someone whose board changes Rave has not seen for this
/// long: their changes were cut off the sync; read the state.
const NOTICE_WITHOUT_STATE: Duration = Duration::from_secs(120);

/// Whether a room is a shared board (by its type, fixed at creation).
pub fn is_board(room: &Room) -> bool {
    room.room_type().is_some_and(|t| t.to_string() == shared::ROOM_TYPE)
}

fn now_ms() -> i64 {
    chrono::Utc::now().timestamp_millis()
}

fn short(user: &str) -> &str {
    &user[..user.len().min(8)]
}

// ---------------------------------------------------------------------------
// Waking a user's workers when they queue a change
// ---------------------------------------------------------------------------

/// A worker's wake-up: a change queued, or (`sweep`) the user's rooms
/// changed in a way no live event tells.
#[derive(Default)]
struct Wake {
    notify: Notify,
    sweep: AtomicBool,
}

type Wakers = StdMutex<HashMap<String, Vec<Weak<Wake>>>>;
static WAKERS: OnceLock<Wakers> = OnceLock::new();

fn wakers() -> &'static Wakers {
    WAKERS.get_or_init(|| {
        shared::set_waker(Box::new(wake));
        StdMutex::new(HashMap::new())
    })
}

fn register(user: &str, n: &Arc<Wake>) {
    let mut w = wakers().lock().unwrap();
    let list = w.entry(user.to_string()).or_default();
    list.retain(|x| x.strong_count() > 0);
    list.push(Arc::downgrade(n));
}

/// Wake the user's board workers (a change was queued).
pub fn wake(user: &str) {
    let Some(w) = WAKERS.get() else { return };
    for n in w.lock().unwrap().get(user).into_iter().flatten().filter_map(Weak::upgrade) {
        n.notify.notify_one();
    }
}

/// Have the user's board workers look over the rooms now (a room settled
/// as joined without a membership event in the sync).
pub fn rooms_changed(user: &str) {
    let Some(w) = WAKERS.get() else { return };
    for n in w.lock().unwrap().get(user).into_iter().flatten().filter_map(Weak::upgrade) {
        n.sweep.store(true, Ordering::Relaxed);
        n.notify.notify_one();
    }
}

// ---------------------------------------------------------------------------
// Power levels
// ---------------------------------------------------------------------------

fn level(u: UserPowerLevel) -> i64 {
    match u {
        UserPowerLevel::Int(i) => i.into(),
        _ => i64::MAX,
    }
}

/// A member's power level in a board room (0 when it cannot be read; a
/// room creator in room version 12: `i64::MAX`).
pub async fn member_level(room: &Room, who: &str) -> i64 {
    let (Ok(pl), Ok(uid)) = (room.power_levels().await, matrix_sdk::ruma::OwnedUserId::try_from(who)) else { return 0 };
    level(pl.for_user(&uid))
}

/// The room's power levels as the board uses them, and its joined members.
pub async fn levels(room: &Room) -> Option<(shared::Levels, i64)> {
    let pl = room.power_levels().await.ok()?;
    let me = level(pl.for_user(room.own_user_id()));
    let state_default: i64 = pl.state_default.into();
    let event = |t: &str| pl.events.get(&TimelineEventType::from(t)).map(|i| i64::from(*i)).unwrap_or(state_default);
    let roles = event("m.room.power_levels");
    let l = shared::Levels {
        me,
        card: event(shared::CARD_EVENT).max(event(shared::PLACE_EVENT)),
        manage: event(shared::BOARD_EVENT),
        invite: pl.invite.into(),
        kick: pl.kick.into(),
        roles,
        users_default: pl.users_default.into(),
    };
    Some((l, room.joined_members_count() as i64))
}

/// The room's power levels content as the homeserver has it (to change
/// one user's role without losing anything else).
pub async fn power_levels_content(client: &Client, room: &Room) -> Result<Value, String> {
    let req = get_state_event_for_key::v3::Request::new(room.room_id().to_owned(), StateEventType::RoomPowerLevels, String::new());
    let resp = client.send(req).await.map_err(|e| e.to_string())?;
    serde_json::from_str(resp.event_or_content.get()).map_err(|e| e.to_string())
}

/// Who a card is assigned to by the state the user's homeserver holds now
/// (`GET /rooms/{id}/state/{type}/{card}`), read after a claim's echo: a
/// claim through another homeserver that reached the user's first shows
/// here. `None`: not read (no client, the request failed, not a card).
pub async fn assignees_on_server(user: &str, account: &str, room_id: &str, card: &str) -> Option<Vec<String>> {
    let account = if account == Account::External.as_str() { Account::External } else { Account::Main };
    let c = super::global()?.get_account(user, account).await?;
    let rid = OwnedRoomId::try_from(room_id).ok()?;
    let req = get_state_event_for_key::v3::Request::new(rid, StateEventType::from(shared::CARD_EVENT), card.to_string());
    let resp = match c.client.send(req).await {
        Ok(r) => r,
        Err(e) => {
            tracing::info!(error = %e, "Boards: a claimed card's state not read");
            return None;
        }
    };
    let content: Value = serde_json::from_str(resp.event_or_content.get()).ok()?;
    match shared::read_card(&content) {
        shared::CardRead::Card(f) => Some(f.assignees),
        _ => None,
    }
}

// ---------------------------------------------------------------------------
// Creating a board
// ---------------------------------------------------------------------------

fn raw<T>(v: Value) -> Result<Raw<T>, String> {
    Raw::from_json_string(v.to_string()).map_err(|e| e.to_string())
}

/// A new board room: the type, encryption (comments and notices), shared
/// history, the board event, the board's power levels, the people invited.
pub async fn create_room(client: &Client, title: &str, board: Value, invite: Vec<OwnedUserId>) -> Result<Room, matrix_sdk::Error> {
    let mut req = create_room::v3::Request::new();
    req.name = Some(title.to_string());
    req.topic = Some("Shared task board (Rave). Open it in Rave to move cards; changes are posted here.".to_string());
    req.preset = Some(create_room::v3::RoomPreset::PrivateChat);
    req.invite = invite;
    let bad = |e: String| matrix_sdk::Error::UnknownError(e.into());
    req.creation_content = Some(raw(json!({ "type": shared::ROOM_TYPE })).map_err(bad)?);
    req.initial_state = vec![
        raw(json!({ "type": "m.room.encryption", "state_key": "", "content": { "algorithm": "m.megolm.v1.aes-sha2" } })).map_err(bad)?,
        raw(json!({ "type": "m.room.history_visibility", "state_key": "", "content": { "history_visibility": "shared" } })).map_err(bad)?,
        raw(json!({ "type": shared::BOARD_EVENT, "state_key": "", "content": board })).map_err(bad)?,
    ];
    req.power_level_content_override = Some(raw(shared::initial_power_levels()).map_err(bad)?);
    client.create_room(req).await
}

// ---------------------------------------------------------------------------
// The worker
// ---------------------------------------------------------------------------

/// Start looking after the account's boards (called when its client starts).
pub fn spawn(client: &Client, sync: Arc<SyncService>, db: Arc<db::pool::DbPoolManager>, bus: Arc<EventBus>, user: &str, account: Account) -> Vec<tokio::task::JoinHandle<()>> {
    let (tx, rx) = mpsc::unbounded_channel::<(Room, Value)>();
    client.add_event_handler(move |_ev: AnySyncTimelineEvent, room: Room, raw: RawEvent| {
        let tx = tx.clone();
        async move {
            if !is_board(&room) {
                return;
            }
            if let Ok(v) = serde_json::from_str::<Value>(raw.get()) {
                let _ = tx.send((room, v));
            }
        }
    });
    let wake = Arc::new(Wake::default());
    register(user, &wake);
    let w = Worker {
        user: user.to_string(),
        account,
        client: client.clone(),
        sync,
        db,
        bus,
        reads: HashMap::new(),
        read_at: HashMap::new(),
        subscribed: Vec::new(),
        invites: HashSet::new(),
        started: Instant::now(),
        state_from: HashMap::new(),
        sent_at: HashMap::new(),
    };
    vec![tokio::spawn(w.run(rx, wake))]
}

struct Worker {
    user: String,
    account: Account,
    client: Client,
    sync: Arc<SyncService>,
    db: Arc<db::pool::DbPoolManager>,
    bus: Arc<EventBus>,
    /// Full reads asked for: the room, when.
    reads: HashMap<OwnedRoomId, Instant>,
    read_at: HashMap<OwnedRoomId, Instant>,
    subscribed: Vec<OwnedRoomId>,
    /// Board invites already told to the browser.
    invites: HashSet<OwnedRoomId>,
    /// When the worker began: boards found in the first minute (while the
    /// first syncs bring the rooms in) are not new to the user.
    started: Instant,
    /// When a board event from someone last came (room, sender).
    state_from: HashMap<(OwnedRoomId, String), Instant>,
    /// When this board last sent a state event (the per-board pace).
    sent_at: HashMap<i64, Instant>,
}

impl Worker {
    fn account_str(&self) -> &'static str {
        self.account.as_str()
    }

    fn live<'a>(&'a self, room: &'a Room, list: i64) -> board_comments::Live<'a> {
        board_comments::Live { room, pool: &self.db, bus: &self.bus, user: &self.user, list }
    }

    async fn publish(&self, list_id: i64, kind: &str, cards: Vec<String>) {
        self.bus.publish(&self.user, MailEvent::BoardUpdate { list_id, kind: kind.to_string(), cards, by: None, column: None, title: None, joined: false }).await;
    }

    /// The user's move lost to someone else's at the same time: they are
    /// told who moved the card and where it stays.
    async fn publish_lost(&self, room: &Room, list_id: i64, m: shared::LostMove) {
        let name = match OwnedUserId::try_from(m.by.as_str()) {
            Ok(u) => room.get_member_no_sync(&u).await.ok().flatten().and_then(|x| x.display_name().map(str::to_string)),
            Err(_) => None,
        };
        tracing::info!(user = %short(&self.user), list_id, "Boards: a move lost to another at the same time");
        let by = name.filter(|n| !n.trim().is_empty()).unwrap_or(m.by);
        let ev = MailEvent::BoardUpdate { list_id, kind: "move_lost".into(), cards: vec![m.card], by: Some(by), column: Some(m.column), title: Some(m.title), joined: false };
        self.bus.publish(&self.user, ev).await;
    }

    async fn run(mut self, mut rx: mpsc::UnboundedReceiver<(Room, Value)>, wake: Arc<Wake>) {
        // Let the first sync bring the rooms in.
        tokio::time::sleep(Duration::from_secs(3)).await;
        let mut swept: Option<Instant> = None;
        let started = Instant::now();
        loop {
            let every = if started.elapsed() < START { SWEEP_AT_START } else { SWEEP };
            if swept.is_none_or(|t| t.elapsed() >= every) || wake.sweep.swap(false, Ordering::Relaxed) {
                swept = Some(Instant::now());
                self.sweep().await;
            }
            while let Ok((room, v)) = rx.try_recv() {
                self.on_event(&room, &v).await;
            }
            let read_wait = self.read_due().await;
            let send_wait = self.flush().await;
            let wait = [Some(IDLE), read_wait, send_wait, swept.map(|t| every.saturating_sub(t.elapsed()))].into_iter().flatten().min().unwrap_or(IDLE);
            tokio::select! {
                got = rx.recv() => match got {
                    Some((room, v)) => self.on_event(&room, &v).await,
                    None => return,
                },
                _ = wake.notify.notified() => {}
                _ = tokio::time::sleep(wait.max(Duration::from_millis(50))) => {}
            }
        }
    }

    fn read_soon(&mut self, room: &OwnedRoomId, after: Duration) {
        let at = Instant::now() + after;
        self.reads.entry(room.clone()).and_modify(|t| *t = (*t).min(at)).or_insert(at);
    }

    /// Board rooms joined without a list get one; lists of rooms left go;
    /// new invites are told; the rooms are subscribed; old reads redone.
    async fn sweep(&mut self) {
        let own = self.client.user_id().map(|u| u.to_string()).unwrap_or_default();
        let boards: Vec<Room> = self.client.joined_rooms().into_iter().filter(is_board).collect();
        let account = self.account_str();
        let known: Vec<(i64, String)> = match db::pool::with_user_db(&self.db, &self.user, move |c| shared::room_ids(c, account)).await {
            Ok(k) => k,
            Err(e) => {
                tracing::warn!(user = %short(&self.user), error = %e, "Boards: rooms unreadable");
                return;
            }
        };
        for room in &boards {
            let rid = room.room_id().to_string();
            if known.iter().any(|(_, r)| *r == rid) {
                continue;
            }
            let name = room.name().unwrap_or_else(|| "Board".to_string());
            // Joined elsewhere just now, a board someone else made: the
            // browser says where it went (not for boards found at start).
            let joined = self.started.elapsed() >= START && !room.creators().unwrap_or_default().iter().any(|c| c.as_str() == own);
            let title = name.clone();
            let (rid2, own2) = (rid.clone(), own.clone());
            match db::pool::with_user_db(&self.db, &self.user, move |c| shared::create_list(c, account, &rid2, &own2, &name)).await {
                Ok(Some(list)) => {
                    tracing::info!(user = %short(&self.user), list, "Boards: a board room joined");
                    self.read_soon(&room.room_id().to_owned(), Duration::ZERO);
                    let ev = MailEvent::BoardUpdate { list_id: list, kind: "added".into(), cards: Vec::new(), by: None, column: None, title: joined.then_some(title), joined };
                    self.bus.publish(&self.user, ev).await;
                }
                Ok(None) => tracing::info!(user = %short(&self.user), "Boards: at the most shared boards; a joined board is not shown"),
                Err(e) => tracing::warn!(user = %short(&self.user), error = %e, "Boards: no list for a joined board"),
            }
        }
        // Rooms the user is no longer in.
        for (list, rid) in &known {
            let Ok(id) = OwnedRoomId::try_from(rid.as_str()) else { continue };
            let Some(room) = self.client.get_room(&id) else { continue };
            if matches!(room.state(), RoomState::Left | RoomState::Banned) {
                self.gone(*list).await;
            }
        }
        // Subscriptions: every board room, for its timeline.
        let mut ids: Vec<OwnedRoomId> = boards.iter().map(|r| r.room_id().to_owned()).collect();
        ids.sort();
        if ids != self.subscribed {
            let refs: Vec<&matrix_sdk::ruma::RoomId> = ids.iter().map(|r| r.as_ref()).collect();
            self.sync.room_list_service().set_room_subscriptions(&refs).await;
            self.subscribed = ids.clone();
        }
        // Every board read at start, then every few hours.
        for (i, id) in ids.iter().enumerate() {
            if self.read_at.get(id).is_none_or(|t| t.elapsed() >= FULL_READ) && !self.reads.contains_key(id) {
                self.read_soon(id, Duration::from_millis(200 * i as u64));
            }
        }
        // New board invites: the Tasks view lists them.
        let invited: HashSet<OwnedRoomId> = self.client.invited_rooms().into_iter().filter(is_board).map(|r| r.room_id().to_owned()).collect();
        if invited.iter().any(|r| !self.invites.contains(r)) {
            self.publish(0, "invite", Vec::new()).await;
        }
        self.invites = invited;
    }

    /// The user is out of a board: its list carries on as their own.
    async fn gone(&mut self, list: i64) {
        match db::pool::with_user_db(&self.db, &self.user, move |c| shared::detach(c, list)).await {
            Ok(kept) => {
                tracing::info!(user = %short(&self.user), list, "Boards: left a board; its cards are kept");
                self.publish(list, "gone", kept.map(|k| k.to_string()).into_iter().collect()).await;
            }
            Err(e) => tracing::warn!(user = %short(&self.user), error = %e, "Boards: could not detach a board left"),
        }
    }

    async fn list_of(&self, room: &Room) -> Option<i64> {
        let (account, rid) = (self.account_str(), room.room_id().to_string());
        db::pool::with_user_db(&self.db, &self.user, move |c| shared::list_for_room(c, account, &rid)).await.ok().flatten()
    }

    async fn update_levels(&self, room: &Room, list: i64) {
        if let Some((l, members)) = levels(room).await {
            let _ = db::pool::with_user_db(&self.db, &self.user, move |c| shared::set_levels(c, list, &l, Some(members))).await;
        }
    }

    async fn on_event(&mut self, room: &Room, v: &Value) {
        let kind = v["type"].as_str().unwrap_or_default();
        let sender = v["sender"].as_str().unwrap_or_default().to_string();
        let own = self.client.user_id().is_some_and(|u| u.as_str() == sender);
        let rid = room.room_id().to_owned();
        if kind == "m.room.member" && v["state_key"].as_str() == self.client.user_id().map(|u| u.as_str()) {
            match v["content"]["membership"].as_str() {
                Some("join") => {
                    // Joined here or elsewhere: the sweep makes its list.
                    self.sweep().await;
                    return;
                }
                Some("leave" | "ban") => {
                    if let Some(list) = self.list_of(room).await {
                        self.gone(list).await;
                    }
                    return;
                }
                _ => {}
            }
        }
        let Some(list) = self.list_of(room).await else { return };
        match kind {
            shared::BOARD_EVENT | shared::CARD_EVENT | shared::PLACE_EVENT => {
                let Some(ev) = StateEvent::parse(v) else { return };
                if !own {
                    self.state_from.insert((rid.clone(), sender.clone()), Instant::now());
                }
                // Who the card was assigned to, for the notice after it went in.
                let held = if kind == shared::CARD_EVENT && !own { board_comments::held_assignees(&self.live(room, list), &ev.state_key).await } else { None };
                let applied = db::pool::with_user_db(&self.db, &self.user, move |c| shared::apply_live(c, list, &ev)).await;
                if held.is_some() {
                    board_comments::on_card_event(&self.live(room, list), v, held).await;
                }
                match applied {
                    Ok(o) => {
                        if o.gap {
                            self.read_soon(&rid, READ_SOON);
                        }
                        if !o.conflicts.is_empty() {
                            self.publish(list, "conflict", o.conflicts.clone()).await;
                        }
                        for m in o.moves {
                            self.publish_lost(room, list, m).await;
                        }
                        if o.changed {
                            let card = v["state_key"].as_str().filter(|k| !k.is_empty()).map(str::to_string);
                            self.publish(list, "changed", card.into_iter().collect()).await;
                        }
                    }
                    Err(e) => tracing::warn!(user = %short(&self.user), error = %e, "Boards: event not applied"),
                }
            }
            "m.room.power_levels" | "m.room.member" => {
                self.update_levels(room, list).await;
                self.publish(list, "changed", Vec::new()).await;
            }
            "m.room.name" if !own => {
                // The board's title names the list; a name set elsewhere is
                // shown until the board's own title changes.
            }
            "m.room.redaction" => {
                let target = v["redacts"].as_str().or_else(|| v["content"]["redacts"].as_str()).map(str::to_string);
                if let Some(t) = target {
                    let t2 = t.clone();
                    let hit = db::pool::with_user_db(&self.db, &self.user, move |c| shared::holds_event(c, list, &t)).await.unwrap_or(false);
                    if hit {
                        self.read_soon(&rid, Duration::ZERO);
                    }
                    // A deleted comment leaves its card's count.
                    let uncounted = db::pool::with_user_db(&self.db, &self.user, move |c| {
                        let news = crate::tasks::seen::forget_event(c, list, &t2)?;
                        Ok(comments::unindex_comment(c, list, &t2)? || news)
                    })
                    .await
                    .unwrap_or(false);
                    if uncounted {
                        self.publish(list, "changed", Vec::new()).await;
                    }
                }
            }
            "m.room.message" if comments::root_card(&v["content"]).is_some() || comments::thread_of(&v["content"]).is_some() => {
                // A card's comment, or a thread's root: not a change notice.
                board_comments::on_message(&self.live(room, list), v, own).await;
            }
            "m.room.encrypted" if comments::thread_of(&v["content"]).is_some() => {
                // A comment not decrypted yet (its key still on the way; the
                // relation is in the clear): counted now, looked at again
                // once it is.
                board_comments::index_live(&self.live(room, list), v).await;
                board_comments::retry_encrypted(room.clone(), self.db.clone(), self.bus.clone(), self.user.clone(), list, v.clone(), own);
            }
            "m.room.message" | "m.room.encrypted" if !own => {
                // A notice whose changes the sync did not bring (a busy
                // room's timeline is cut): read the state.
                let seen = self.state_from.get(&(rid.clone(), sender)).is_some_and(|t| t.elapsed() < NOTICE_WITHOUT_STATE);
                if !seen {
                    self.read_soon(&rid, Duration::from_secs(5));
                }
            }
            _ => {}
        }
    }

    /// Full reads that are due; returns how long until the next one.
    async fn read_due(&mut self) -> Option<Duration> {
        let now = Instant::now();
        let due: Vec<OwnedRoomId> = self.reads.iter().filter(|(_, t)| **t <= now).map(|(r, _)| r.clone()).collect();
        for rid in due {
            self.reads.remove(&rid);
            self.read_at.insert(rid.clone(), Instant::now());
            if let Some(room) = self.client.get_room(&rid)
                && room.state() == RoomState::Joined
                && let Err(e) = read_state(&self.client, &room, &self.db, &self.user, self.account).await
            {
                tracing::warn!(user = %short(&self.user), error = %e, "Boards: state not read");
                self.read_soon(&rid, RETRY);
                continue;
            }
            if let Some(room) = self.client.get_room(&rid)
                && let Some(list) = self.list_of(&room).await
            {
                self.publish(list, "changed", Vec::new()).await;
            }
        }
        self.reads.values().min().map(|t| t.saturating_duration_since(Instant::now()))
    }

    /// Send what is due; returns how long until more is.
    async fn flush(&mut self) -> Option<Duration> {
        let account = self.account_str();
        let rooms = db::pool::with_user_db(&self.db, &self.user, move |c| shared::rooms(c, account)).await.unwrap_or_default();
        let mut next: Option<Duration> = None;
        for r in rooms {
            let list = r.list_id;
            let now = now_ms();
            let (due, stale) = match db::pool::with_user_db(&self.db, &self.user, move |c| shared::next_due(c, list, now)).await {
                Ok(x) => x,
                Err(_) => continue,
            };
            let Ok(rid) = OwnedRoomId::try_from(r.room_id.as_str()) else { continue };
            if stale && !self.reads.contains_key(&rid) {
                self.read_soon(&rid, Duration::ZERO);
            }
            let Some(due) = due else { continue };
            if due > now {
                let d = Duration::from_millis((due - now) as u64);
                next = Some(next.map_or(d, |n| n.min(d)));
                continue;
            }
            let Some(room) = self.client.get_room(&rid).filter(|r| r.state() == RoomState::Joined) else { continue };
            // Sent something: more may be due at once. Nothing (changes
            // waiting for an echo): look again shortly; the echo itself
            // wakes the worker sooner.
            let d = if self.send_board(&room, list).await > 0 { Duration::from_millis(50) } else { Duration::from_secs(2) };
            next = Some(next.map_or(d, |n| n.min(d)));
        }
        next
    }

    /// Send a board's due changes; returns how many went out.
    async fn send_board(&mut self, room: &Room, list: i64) -> usize {
        let now = now_ms();
        let (jobs, conflicts) = match db::pool::with_user_db(&self.db, &self.user, move |c| shared::due_jobs(c, list, now)).await {
            Ok(x) => x,
            Err(e) => {
                tracing::warn!(user = %short(&self.user), error = %e, "Boards: outbox unreadable");
                return 0;
            }
        };
        if !conflicts.is_empty() {
            self.publish(list, "conflict", conflicts).await;
        }
        let gap = Duration::from_millis(1000 / SENDS_PER_SECOND);
        let mut changed = false;
        let mut sent = 0;
        for job in jobs {
            match job {
                shared::Job::State { entry, event_type, state_key, content, sent_on, base, taken } => {
                    if let Some(t) = self.sent_at.get(&list) {
                        let since = t.elapsed();
                        if since < gap {
                            tokio::time::sleep(gap - since).await;
                        }
                    }
                    self.sent_at.insert(list, Instant::now());
                    let title = (event_type == shared::BOARD_EVENT).then(|| content["title"].as_str().map(str::to_string)).flatten();
                    match room.send_state_event_raw(event_type, &state_key, content).await {
                        Ok(resp) => {
                            sent += 1;
                            let id = resp.event_id.to_string();
                            let now = now_ms();
                            let _ = db::pool::with_user_db(&self.db, &self.user, move |c| shared::state_sent(c, entry, &id, sent_on.as_deref(), &base, &taken, now)).await;
                            // The room's name follows the board's title.
                            if let Some(t) = title.filter(|t| room.name().as_deref() != Some(t.as_str()))
                                && let Err(e) = room.set_name(t).await
                            {
                                tracing::debug!(error = %e, "Boards: room name not set");
                            }
                        }
                        Err(e) => {
                            let retry = retry_at(&e);
                            tracing::info!(user = %short(&self.user), error = %e, retry = retry.is_some(), "Boards: change not sent");
                            let now = now_ms();
                            let _ = db::pool::with_user_db(&self.db, &self.user, move |c| {
                                shared::send_failed(c, list, &[entry], retry, now)?;
                                // The rest of the board's waits too (a shared list's cards).
                                retry.map_or(Ok(()), |at| shared::hold_back(c, list, at))
                            })
                            .await;
                            changed = true;
                            if retry.is_some() {
                                break;
                            }
                        }
                    }
                }
                shared::Job::Notice { entries, content } => match room.send_raw("m.room.message", content).await {
                    Ok(_) => {
                        sent += 1;
                        let now = now_ms();
                        let _ = db::pool::with_user_db(&self.db, &self.user, move |c| shared::notice_sent(c, list, &entries, now)).await;
                    }
                    Err(e) => {
                        let retry = retry_at(&e);
                        tracing::info!(user = %short(&self.user), error = %e, "Boards: notice not sent");
                        let now = now_ms();
                        let _ = db::pool::with_user_db(&self.db, &self.user, move |c| shared::send_failed(c, list, &entries, retry, now)).await;
                    }
                },
            }
        }
        if changed {
            self.publish(list, "changed", Vec::new()).await;
        }
        sent
    }
}

/// When to send again after an error (`None`: refused for good).
fn retry_at(e: &matrix_sdk::Error) -> Option<i64> {
    let now = now_ms();
    match e.client_api_error_kind() {
        Some(ErrorKind::LimitExceeded(d)) => {
            let wait = match &d.retry_after {
                Some(RetryAfter::Delay(d)) => *d,
                Some(RetryAfter::DateTime(t)) => t.duration_since(std::time::SystemTime::now()).unwrap_or_default(),
                None => Duration::from_secs(5),
            };
            Some(now + wait.min(Duration::from_secs(600)).as_millis() as i64)
        }
        Some(ErrorKind::Forbidden | ErrorKind::TooLarge | ErrorKind::BadJson | ErrorKind::InvalidParam | ErrorKind::NotJson | ErrorKind::BadState) => None,
        _ => Some(now + RETRY.as_millis() as i64),
    }
}

/// [`read_state`]'s error when the user is on [`shared::MAX_SHARED_BOARDS`] already.
pub const OVER_LIMIT: &str = "too many shared boards";

/// Read a board room's whole state into its list (made when missing).
pub async fn read_state(client: &Client, room: &Room, pool: &db::pool::DbPoolManager, user: &str, account: Account) -> Result<i64, String> {
    let resp = client.send(get_state_events::v3::Request::new(room.room_id().to_owned())).await.map_err(|e| e.to_string())?;
    let state: Vec<Value> = resp.room_state.iter().filter_map(|r| serde_json::from_str::<Value>(r.json().get()).ok()).collect();
    let events: Vec<StateEvent> = state.iter().filter_map(StateEvent::parse).collect();
    let (acc, rid, own) = (account.as_str(), room.room_id().to_string(), client.user_id().map(|u| u.to_string()).unwrap_or_default());
    let name = room.name().unwrap_or_else(|| "Board".to_string());
    // From the state just read: the client's copy of a room it made or
    // joined a moment ago has no power levels or members yet.
    let levels = match shared::levels_from_state(&state, &own) {
        Some(l) => Some(l),
        None => levels(room).await,
    };
    let now = now_ms();
    db::pool::with_user_db(pool, user, move |c| {
        let Some(list) = shared::create_list(c, acc, &rid, &own, &name)? else { return Err(OVER_LIMIT.to_string()) };
        if let Some((l, members)) = levels {
            shared::set_levels(c, list, &l, Some(members))?;
        }
        shared::apply_full(c, list, &events, now)?;
        Ok(list)
    })
    .await
}
