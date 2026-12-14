//! Per-room notification levels and snoozes (branch `matrix-mute`).
//!
//! - A room's level is its Matrix notification mode, kept in the user's push
//!   rules through the SDK's `NotificationSettings`, so other Matrix clients
//!   see the same: `all` (AllMessages), `mentions` (MentionsAndKeywordsOnly)
//!   and `off` (Mute). Without a rule of the user's own for the room, the
//!   account's default for that kind of room.
//! - A snooze mutes the room in Matrix and keeps, in the user's database
//!   (`chat_snooze`), when it ends and the mode to go back to; a task per
//!   client sets that mode again when the time is up, also after a restart
//!   (an overdue snooze ends when the client starts).
//! - `off` (and snoozed): no push and nothing on the Chat icon. `mentions`:
//!   push and count only what the push rules notify about (mentions of the
//!   user, keywords) and, pushed by Rave, replies to the user's messages and
//!   mentions of their network ghosts that the rules do not see.
//! - Login keys (`whatsapp:46700000000`): a room's network and the bridge's
//!   login id, lower case, for muting one of several logins on a network
//!   (Settings → Chat, `chat_muted_logins`).

use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

use matrix_sdk::notification_settings::{IsEncrypted, IsOneToOne, NotificationSettings, RoomNotificationMode};
use matrix_sdk::ruma::events::{AnyRoomAccountDataEventContent, RoomAccountDataEventType};
use matrix_sdk::ruma::serde::Raw;
use matrix_sdk::ruma::{OwnedRoomId, RoomId};
use matrix_sdk::{Client, Room, RoomState};
use serde_json::Value;
use tokio::sync::{Notify, OnceCell};

use super::rooms::RoomMeta;
use super::{now_ms, short, Account};
use crate::db;
use crate::realtime::events::{EventBus, MailEvent};

/// Longest snooze (a week, with room to spare for "until 08:00" after it).
pub const MAX_SNOOZE: Duration = Duration::from_secs(8 * 24 * 3600);
/// A snooze whose end could not be applied (homeserver away) is tried again
/// this much later.
const RESTORE_RETRY: Duration = Duration::from_secs(60);
/// How long a snooze of a room the client does not know is kept (the room
/// may come with the first sync); then it is forgotten.
const GIVE_UP_UNKNOWN: Duration = Duration::from_secs(24 * 3600);
/// How long the snooze task waits for the first sync's rooms at start.
const FIRST_SYNC_WAIT: Duration = Duration::from_secs(120);

/// How a room notifies.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Level {
    All,
    Mentions,
    Off,
}

impl Level {
    pub fn as_str(self) -> &'static str {
        match self {
            Level::All => "all",
            Level::Mentions => "mentions",
            Level::Off => "off",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "all" => Some(Level::All),
            "mentions" => Some(Level::Mentions),
            "off" => Some(Level::Off),
            _ => None,
        }
    }

    fn mode(self) -> RoomNotificationMode {
        match self {
            Level::All => RoomNotificationMode::AllMessages,
            Level::Mentions => RoomNotificationMode::MentionsAndKeywordsOnly,
            Level::Off => RoomNotificationMode::Mute,
        }
    }

    fn from_mode(m: RoomNotificationMode) -> Self {
        match m {
            RoomNotificationMode::AllMessages => Level::All,
            RoomNotificationMode::MentionsAndKeywordsOnly => Level::Mentions,
            RoomNotificationMode::Mute => Level::Off,
        }
    }
}

/// What a snooze goes back to: a level, or `default` (no rule of the
/// user's own for the room).
const DEFAULT: &str = "default";

/// A login key: `<network>:<login id>`, lower case.
pub fn login_key(network: &str, login_id: &str) -> String {
    format!("{}:{}", network.to_lowercase(), login_id.to_lowercase())
}

#[derive(Clone, Debug)]
struct Snoozed {
    /// When to end it next (moved on by a retry).
    until_ms: i64,
    /// When it was set to end.
    ends_ms: i64,
    previous: String,
}

/// One client's notification settings and snoozed rooms.
pub struct Mute {
    client: Client,
    /// One `NotificationSettings` for the client's life: it follows the
    /// push rules as they sync and knows its own changes at once (a fresh one
    /// reads the store, which has them only after the next sync).
    settings: OnceCell<NotificationSettings>,
    snoozes: std::sync::Mutex<HashMap<OwnedRoomId, Snoozed>>,
    /// A snooze was set: the expiry task looks again.
    wake: Notify,
}

impl Mute {
    pub fn new(client: Client) -> Self {
        Self { client, settings: OnceCell::new(), snoozes: std::sync::Mutex::new(HashMap::new()), wake: Notify::new() }
    }

    pub async fn settings(&self) -> &NotificationSettings {
        self.settings.get_or_init(|| self.client.notification_settings()).await
    }

    /// When the room's snooze ends (ms), if it is snoozed.
    pub fn snoozed_until(&self, room: &RoomId) -> Option<i64> {
        self.snoozes.lock().unwrap().get(room).map(|s| s.until_ms)
    }

    /// The room's level and whether it is the user's own choice for the room
    /// (else the account's default for such rooms). A snoozed room is `off`.
    pub async fn level(&self, room: &Room) -> (Level, bool) {
        if self.snoozed_until(room.room_id()).is_some() {
            return (Level::Off, true);
        }
        let settings = self.settings().await;
        if let Some(m) = settings.get_user_defined_room_notification_mode(room.room_id()).await {
            return (Level::from_mode(m), true);
        }
        // As the SDK's `Room::notification_mode`: one to one is two members.
        let encrypted = room.latest_encryption_state().await.map(|s| s.is_encrypted()).unwrap_or(false);
        let one_to_one = room.active_members_count() == 2;
        let mode = settings.get_default_room_notification_mode(IsEncrypted::from(encrypted), IsOneToOne::from(one_to_one)).await;
        (Level::from_mode(mode), false)
    }

    /// What a snooze started now would go back to: the room's own rule, or
    /// `default`; for a room already snoozed, what that one goes back to.
    async fn current_for_snooze(&self, room: &RoomId) -> String {
        if let Some(s) = self.snoozes.lock().unwrap().get(room) {
            return s.previous.clone();
        }
        match self.settings().await.get_user_defined_room_notification_mode(room).await {
            Some(m) => Level::from_mode(m).as_str().to_string(),
            None => DEFAULT.to_string(),
        }
    }

    /// Set the room's push rules to `previous` (a level or `default`).
    async fn apply(&self, room: &RoomId, previous: &str) -> Result<(), String> {
        let settings = self.settings().await;
        match Level::parse(previous) {
            Some(level) => settings.set_room_notification_mode(room, level.mode()).await,
            None => settings.delete_user_defined_room_rules(room).await,
        }
        .map_err(|e| format!("push rules: {e}"))
    }

    fn load(&self, list: Vec<db::chat_snooze::Snooze>) {
        let mut map = self.snoozes.lock().unwrap();
        for s in list {
            if let Ok(id) = OwnedRoomId::try_from(s.room_id.as_str()) {
                map.insert(id, Snoozed { until_ms: s.until_ms, ends_ms: s.until_ms, previous: s.previous });
            }
        }
    }

    /// The snoozes due at `now` (ms).
    fn due(&self, now: i64) -> Vec<(OwnedRoomId, String)> {
        self.snoozes.lock().unwrap().iter().filter(|(_, s)| s.until_ms <= now).map(|(r, s)| (r.clone(), s.previous.clone())).collect()
    }

    fn next_due(&self) -> Option<i64> {
        self.snoozes.lock().unwrap().values().map(|s| s.until_ms).min()
    }

    /// Whether a snooze should have ended more than `by` ago.
    fn overdue_by(&self, room: &RoomId, now: i64, by: Duration) -> bool {
        self.snoozes.lock().unwrap().get(room).is_none_or(|s| now - s.ends_ms > by.as_millis() as i64)
    }

    fn postpone(&self, room: &RoomId, until_ms: i64) {
        if let Some(s) = self.snoozes.lock().unwrap().get_mut(room) {
            s.until_ms = until_ms;
        }
    }
}

/// Room account data with when the user muted the room in Rave (ms), so the
/// chat list can keep a muted room where it was instead of moving it up with
/// every new message. Account data, not the database: it follows the user to
/// other Rave servers and needs no migration.
const MUTED_SINCE: &str = "se.sensnology.rave.muted_since";

/// When the user muted the room in Rave (ms); None when not known (muted in
/// another client, or before Rave kept it).
pub async fn muted_since(room: &Room) -> Option<i64> {
    let raw = room.account_data(RoomAccountDataEventType::from(MUTED_SINCE)).await.ok()??;
    let v: Value = serde_json::from_str(raw.json().get()).ok()?;
    v.get("content")?.get("since")?.as_i64()
}

/// Note now as the time the room was muted. Only for the list's order, so a
/// failure is logged and the mute stands.
async fn mark_muted(room: &Room) {
    let content = serde_json::json!({ "since": super::now_ms() as i64 }).to_string();
    let Ok(raw) = Raw::<AnyRoomAccountDataEventContent>::from_json_string(content) else { return };
    if let Err(e) = room.set_account_data_raw(RoomAccountDataEventType::from(MUTED_SINCE), raw).await {
        tracing::warn!(error = %e, "Matrix: could not note when a room was muted");
    }
}

/// Set a room's level (and end its snooze, if any).
pub async fn set_level(meta: &RoomMeta, pool: &db::pool::DbPoolManager, user: &str, account: Account, room: &Room, level: Level) -> Result<(), String> {
    let id = room.room_id().to_owned();
    meta.mute.apply(&id, level.as_str()).await?;
    if level == Level::Off {
        mark_muted(room).await;
    }
    end_snooze_record(&meta.mute, pool, user, account, &id).await
}

/// Mute a room until `until_ms`; it goes back to its level then.
pub async fn snooze(meta: &RoomMeta, pool: &db::pool::DbPoolManager, user: &str, account: Account, room: &Room, until_ms: i64) -> Result<(), String> {
    let id = room.room_id().to_owned();
    let previous = meta.mute.current_for_snooze(&id).await;
    meta.mute.apply(&id, Level::Off.as_str()).await?;
    let (acc, rid, prev) = (account.as_str(), id.to_string(), previous.clone());
    if let Err(e) = db::pool::with_user_db(pool, user, move |c| db::chat_snooze::set(c, acc, &rid, until_ms, &prev)).await {
        // Not kept, so it would never end: no snooze, the level as before.
        if !meta.mute.snoozes.lock().unwrap().contains_key(&id) {
            let _ = meta.mute.apply(&id, &previous).await;
        }
        return Err(e);
    }
    meta.mute.snoozes.lock().unwrap().insert(id, Snoozed { until_ms, ends_ms: until_ms, previous });
    meta.mute.wake.notify_one();
    mark_muted(room).await;
    Ok(())
}

/// End a room's snooze now: back to what it was.
pub async fn unsnooze(meta: &RoomMeta, pool: &db::pool::DbPoolManager, user: &str, account: Account, room: &Room) -> Result<(), String> {
    let id = room.room_id().to_owned();
    let previous = meta.mute.snoozes.lock().unwrap().get(&id).map(|s| s.previous.clone());
    let Some(previous) = previous else { return Ok(()) };
    meta.mute.apply(&id, &previous).await?;
    end_snooze_record(&meta.mute, pool, user, account, &id).await
}

async fn end_snooze_record(mute: &Mute, pool: &db::pool::DbPoolManager, user: &str, account: Account, room: &RoomId) -> Result<(), String> {
    if mute.snoozes.lock().unwrap().remove(room).is_none() {
        return Ok(());
    }
    let (acc, rid) = (account.as_str(), room.to_string());
    db::pool::with_user_db(pool, user, move |c| db::chat_snooze::delete(c, acc, &rid)).await.map(|_| ())
}

/// What the snooze task works with.
struct Ctx {
    meta: Arc<RoomMeta>,
    client: Client,
    bus: Arc<EventBus>,
    pool: Arc<db::pool::DbPoolManager>,
    user: String,
    account: Account,
}

/// Ends snoozes when their time is up (loaded from the database when the
/// client starts, so a restart keeps them), and sends the chat list a room's
/// new summary when its level changed (here, or in another client: push
/// rules sync).
pub fn spawn_task(
    meta: Arc<RoomMeta>,
    client: Client,
    bus: Arc<EventBus>,
    pool: Arc<db::pool::DbPoolManager>,
    user: String,
    account: Account,
) -> tokio::task::JoinHandle<()> {
    let cx = Ctx { meta, client, bus, pool, user, account };
    tokio::spawn(async move {
        let (meta, client, user) = (&cx.meta, &cx.client, &cx.user);
        let acc = cx.account.as_str();
        match db::pool::with_user_db(&cx.pool, user, move |c| db::chat_snooze::list(c, acc)).await {
            Ok(list) => meta.mute.load(list),
            Err(e) => tracing::warn!(user = %short(user), error = %e, "Matrix: could not load chat snoozes"),
        }
        // Snoozes that ran out while the client was away wait for the first
        // sync: before it the push rules read as empty and no room is known,
        // so ending them would drop the record and leave the room muted.
        let synced_by = tokio::time::Instant::now() + FIRST_SYNC_WAIT;
        while client.joined_rooms().is_empty() && tokio::time::Instant::now() < synced_by {
            tokio::time::sleep(Duration::from_secs(2)).await;
        }
        tokio::time::sleep(Duration::from_secs(5)).await;
        let mut changes = meta.mute.settings().await.subscribe_to_changes();
        let mut levels: HashMap<OwnedRoomId, (Level, bool)> = HashMap::new();
        for room in client.joined_rooms() {
            levels.insert(room.room_id().to_owned(), meta.mute.level(&room).await);
        }
        let mut follow_changes = true;
        loop {
            let wait = meta.mute.next_due().map_or(Duration::from_secs(3600), |t| Duration::from_millis(t.saturating_sub(now_ms() as i64).max(0) as u64));
            tokio::select! {
                _ = tokio::time::sleep(wait) => {
                    for (room, previous) in meta.mute.due(now_ms() as i64) {
                        end_due(&cx, &room, &previous).await;
                    }
                }
                _ = meta.mute.wake.notified() => {}
                r = changes.recv(), if follow_changes => match r {
                    Ok(()) | Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => {
                        for room in client.joined_rooms() {
                            let now = meta.mute.level(&room).await;
                            let before = levels.insert(room.room_id().to_owned(), now);
                            if before.is_some_and(|b| b != now) && let Some(summary) = meta.visible_summary(user, &room).await {
                                cx.bus.publish(user, MailEvent::ChatRoomUpdate { room: summary }).await;
                            }
                        }
                    }
                    Err(_) => follow_changes = false,
                },
            }
        }
    })
}

/// A snooze is up: the room goes back to its level (unless it was unmuted
/// meanwhile, in another client), and the chat list hears of it.
async fn end_due(cx: &Ctx, room: &RoomId, previous: &str) {
    let (meta, user) = (&cx.meta, cx.user.as_str());
    let known = cx.client.get_room(room);
    if known.is_none() && !meta.mute.overdue_by(room, now_ms() as i64, GIVE_UP_UNKNOWN) {
        // Not synced yet (or the store is new): try again later instead of
        // forgetting the snooze with the room still muted.
        meta.mute.postpone(room, now_ms() as i64 + RESTORE_RETRY.as_millis() as i64);
        return;
    }
    let still_muted = matches!(meta.mute.settings().await.get_user_defined_room_notification_mode(room).await, Some(RoomNotificationMode::Mute));
    let joined = known.filter(|r| r.state() == RoomState::Joined);
    if still_muted
        && joined.is_some()
        && let Err(e) = meta.mute.apply(room, previous).await
    {
        tracing::warn!(user = %short(user), error = %e, "Matrix: could not end a chat snooze; trying again");
        meta.mute.postpone(room, now_ms() as i64 + RESTORE_RETRY.as_millis() as i64);
        return;
    }
    if let Err(e) = end_snooze_record(&meta.mute, &cx.pool, user, cx.account, room).await {
        tracing::warn!(user = %short(user), error = %e, "Matrix: could not forget a chat snooze");
        meta.mute.snoozes.lock().unwrap().remove(room);
    }
    tracing::info!(user = %short(user), "Matrix: chat snooze ended");
    if let Some(r) = joined && let Some(summary) = meta.visible_summary(user, &r).await {
        cx.bus.publish(user, MailEvent::ChatRoomUpdate { room: summary }).await;
    }
}

/// Whether a message mentions the user in a way the push rules may not see:
/// `m.mentions.user_ids` or a `matrix.to` link in the HTML naming one of the
/// user's ids (their Matrix account, or a ghost of their own network login,
/// which a bridge mentions when the user is not double puppeted).
pub fn mentions_own(content: &Value, is_own: impl Fn(&str) -> bool) -> bool {
    let listed = content["m.mentions"]["user_ids"].as_array().is_some_and(|ids| ids.iter().filter_map(Value::as_str).any(&is_own));
    listed
        || content["formatted_body"].as_str().is_some_and(|html| {
            html.split("https://matrix.to/#/").skip(1).any(|rest| {
                let id: String = rest.chars().take_while(|c| !matches!(c, '"' | '\'' | '?' | '<' | '>' | ' ')).collect();
                let id = id.replace("%40", "@").replace("%3A", ":").replace("%3a", ":");
                id.starts_with('@') && is_own(&id)
            })
        })
}

/// The event a message answers, if it is a reply (not a thread's fallback,
/// which only points at the thread's previous message).
pub fn reply_target(content: &Value) -> Option<&str> {
    let rel = &content["m.relates_to"];
    if rel["is_falling_back"] == Value::Bool(true) {
        return None;
    }
    rel["m.in_reply_to"]["event_id"].as_str()
}

/// Whether Rave pushes a message the push rules did not notify about: only
/// in a room set to `mentions`, for a reply to the user or a mention of them
/// the rules missed.
pub fn extra_push(level: Level, rules_notify: bool, mentions_own: bool, reply_to_own: bool) -> bool {
    level == Level::Mentions && !rules_notify && (mentions_own || reply_to_own)
}

/// A snooze's end: `until` must be in the future and at most [`MAX_SNOOZE`]
/// ahead.
pub fn check_until(until_ms: i64, now_ms: i64) -> Result<(), &'static str> {
    if until_ms <= now_ms {
        return Err("the time is past");
    }
    if until_ms - now_ms > MAX_SNOOZE.as_millis() as i64 {
        return Err("too far ahead");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn levels_and_modes() {
        for l in [Level::All, Level::Mentions, Level::Off] {
            assert_eq!(Level::parse(l.as_str()), Some(l));
            assert_eq!(Level::from_mode(l.mode()), l);
        }
        assert_eq!(Level::parse("default"), None);
        assert_eq!(Level::parse("Off"), None);
        assert_eq!(login_key("WhatsApp", "T1-U2"), "whatsapp:t1-u2");
    }

    #[test]
    fn mentions_of_the_user_or_their_ghosts() {
        let own = |id: &str| id == "@anna:example.com" || id == "@whatsapp_46700000001:example.com";
        assert!(mentions_own(&json!({"m.mentions": {"user_ids": ["@bob:example.com", "@anna:example.com"]}}), own));
        assert!(mentions_own(&json!({"m.mentions": {"user_ids": ["@whatsapp_46700000001:example.com"]}}), own));
        assert!(!mentions_own(&json!({"m.mentions": {"user_ids": ["@bob:example.com"]}, "body": "anna"}), own));
        assert!(!mentions_own(&json!({"m.mentions": {"room": true}}), own), "@room is the push rules' to judge");
        let html = r#"Hi <a href="https://matrix.to/#/%40whatsapp_46700000001%3Aexample.com">Anna</a>"#;
        assert!(mentions_own(&json!({"formatted_body": html}), own));
        let other = r#"<a href="https://matrix.to/#/@bob:example.com">Bob</a> and <a href="https://matrix.to/#/!room:example.com">x</a>"#;
        assert!(!mentions_own(&json!({"formatted_body": other}), own));
        assert!(!mentions_own(&json!({}), own));
    }

    #[test]
    fn replies_but_not_thread_fallbacks() {
        let reply = json!({"m.relates_to": {"m.in_reply_to": {"event_id": "$a"}}});
        assert_eq!(reply_target(&reply), Some("$a"));
        let fallback = json!({"m.relates_to": {"rel_type": "m.thread", "event_id": "$root", "is_falling_back": true, "m.in_reply_to": {"event_id": "$b"}}});
        assert_eq!(reply_target(&fallback), None);
        let in_thread = json!({"m.relates_to": {"rel_type": "m.thread", "event_id": "$root", "is_falling_back": false, "m.in_reply_to": {"event_id": "$c"}}});
        assert_eq!(reply_target(&in_thread), Some("$c"));
        assert_eq!(reply_target(&json!({"body": "x"})), None);
    }

    #[test]
    fn rave_pushes_only_what_mentions_mode_misses() {
        assert!(extra_push(Level::Mentions, false, false, true), "a reply to the user");
        assert!(extra_push(Level::Mentions, false, true, false), "a ghost mention the rules missed");
        assert!(!extra_push(Level::Mentions, true, true, true), "the rules notified already");
        assert!(!extra_push(Level::Mentions, false, false, false));
        assert!(!extra_push(Level::Off, false, true, true), "off is off");
        assert!(!extra_push(Level::All, false, true, true), "all: the rules decide");
    }

    #[test]
    fn snooze_times() {
        let now = 1_000_000;
        assert!(check_until(now + 3_600_000, now).is_ok());
        assert!(check_until(now, now).is_err());
        assert!(check_until(now - 1, now).is_err());
        assert!(check_until(now + 7 * 24 * 3_600_000 + 9 * 3_600_000, now).is_ok(), "a week, to 08:00");
        assert!(check_until(now + 9 * 24 * 3_600_000, now).is_err());
    }
}
