//! Comments on the cards of shared boards, in the board's room (feature
//! `matrix`; the format and the parts without Matrix:
//! [`crate::tasks::comments`]; docs/tasks.md "Comments").
//!
//! - **The thread root**: at a card's first comment Rave sends the root
//!   notice ([`comments::root_content`]) and puts its event id into the card
//!   (`thread`). Before it does, it reads the card from the homeserver, so a
//!   root another member's Rave made meanwhile is taken instead.
//! - **Comments** are `m.thread` replies to the root (encrypted in the
//!   encrypted room), sent as the chat sends a thread message. Attachments
//!   go through the chat's own upload route with the root as the thread.
//! - **Reading**: the thread's events from `/relations` (decrypted by the
//!   SDK), every root of the card together, oldest first.
//! - **History**: the card's content and place events, read back one by one
//!   through `unsigned.replaces_state`.
//! - **Counts**: a comment seen live ([`index_live`]) or read goes into
//!   `board_comment_index` (event, card, time), a redaction takes it out;
//!   task lists count from there, never from the homeserver.
//! - **Live** ([`on_card_event`], [`on_message`], from the board worker):
//!   root notices are noted, a comment makes the browser read the card's
//!   comments again, and the user is notified (in Rave and by push) of a
//!   card assigned to them, a comment on their card and a mention of them;
//!   on a board at level `all` everyone else's changes also go into a
//!   bundle (`super::board_digest`).

use matrix_sdk::room::reply::{EnforceThread, Reply};
use matrix_sdk::room::{IncludeRelations, RelationsOptions};
use matrix_sdk::ruma::api::client::state::get_state_event_for_key;
use matrix_sdk::ruma::api::Direction;
use matrix_sdk::ruma::events::relation::RelationType;
use matrix_sdk::ruma::events::room::message::{AddMentions, ReplyWithinThread};
use matrix_sdk::ruma::events::StateEventType;
use matrix_sdk::ruma::{OwnedEventId, OwnedUserId, UInt};
use matrix_sdk::{Client, Room};
use serde_json::{json, Value};

use super::rooms::{message_shown, MEDIA_TYPES};
use super::UserClient;
use crate::db;
use crate::realtime::events::{EventBus, MailEvent};
use crate::tasks::board::Board;
use crate::tasks::comments::{self, CardAt, Reason, Step};
use crate::tasks::shared;

/// Comments read per card at most (the newest).
pub const MAX_COMMENTS: usize = 500;
const PAGE: u32 = 100;
/// State events read back per chain for the history.
const MAX_HISTORY: usize = 40;
/// An event that arrives older than this is not notified (the sync after
/// a long time away brings old ones).
const NOTIFY_RECENT_MS: i64 = 15 * 60 * 1000;
/// The longest comment preview in a notification.
const PREVIEW_CHARS: usize = 120;

/// A card's comments read again by the browser at most this often (a burst
/// of comments is one read at the end of it).
const REFETCH_GAP_MS: i64 = 2_000;
/// A member notifies the user of a board at most this often (in Rave and
/// by push); the rest of their burst is not told.
const NOTIFY_GAP_MS: i64 = 60_000;

static REFETCH: std::sync::LazyLock<std::sync::Mutex<comments::Debounce>> = std::sync::LazyLock::new(|| std::sync::Mutex::new(comments::Debounce::new(REFETCH_GAP_MS)));
static NOTIFIED: std::sync::LazyLock<std::sync::Mutex<comments::Cooldown>> = std::sync::LazyLock::new(|| std::sync::Mutex::new(comments::Cooldown::new(NOTIFY_GAP_MS)));

/// One root made at a time on this server (the check of the homeserver's
/// card and the send belong together).
static ROOT_LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

fn now_ms() -> i64 {
    chrono::Utc::now().timestamp_millis()
}

fn event_id(s: &str) -> Result<OwnedEventId, String> {
    OwnedEventId::try_from(s).map_err(|_| "bad event id".to_string())
}

/// The card's `thread` as the homeserver has it now (another member's Rave
/// may have made the root a moment ago).
async fn thread_on_server(client: &Client, room: &Room, card: &str) -> Option<String> {
    let req = get_state_event_for_key::v3::Request::new(room.room_id().to_owned(), StateEventType::from(shared::CARD_EVENT), card.to_string());
    let resp = client.send(req).await.ok()?;
    let content: Value = serde_json::from_str(resp.event_or_content.get()).ok()?;
    content["thread"].as_str().filter(|t| t.starts_with('$')).map(str::to_string)
}

/// The card's thread root: the one it has, else one made now (the notice
/// sent, the card changed to name it).
pub async fn ensure_root(c: &UserClient, room: &Room, pool: &db::pool::DbPoolManager, user: &str, at: &CardAt) -> Result<String, String> {
    let (list, card) = (at.list_id, at.card.clone());
    let roots = db::pool::with_user_db(pool, user, move |conn| comments::roots(conn, list, &card)).await?;
    if let Some(r) = roots.into_iter().next() {
        return Ok(r);
    }
    let _guard = ROOT_LOCK.lock().await;
    let card = at.card.clone();
    let root = match thread_on_server(&c.client, room, &card).await {
        Some(r) => r,
        None => {
            // Made here meanwhile (another window of the user's)?
            let card2 = card.clone();
            let again = db::pool::with_user_db(pool, user, move |conn| comments::roots(conn, list, &card2)).await?;
            if let Some(r) = again.into_iter().next() {
                return Ok(r);
            }
            let sent = room.send_raw("m.room.message", comments::root_content(&card, &at.title)).await.map_err(|e| e.to_string())?;
            tracing::info!(list, "Boards: a card's comment thread started");
            sent.response.event_id.to_string()
        }
    };
    let (r2, card2) = (root.clone(), card.clone());
    let queued = db::pool::with_user_db(pool, user, move |conn| {
        comments::note_root(conn, list, &r2, &card2)?;
        shared::set_card_thread(conn, list, &card2, &r2)
    })
    .await?;
    if queued {
        shared::wake(user);
    }
    Ok(root)
}

/// A comment as typed in the composer (as a chat message is sent).
pub struct NewComment {
    pub body: String,
    /// The composer's HTML (`body` its plain fallback).
    pub formatted: Option<String>,
    /// `body` as typed (no Markdown).
    pub plain: bool,
    pub mentions: Vec<String>,
    /// Written by an MCP agent for the user.
    pub agent: bool,
}

/// Send a comment into the card's thread; returns its event id.
pub async fn send_comment(room: &Room, root: &str, c: NewComment) -> Result<String, crate::error::AppError> {
    use crate::error::AppError;
    let b = crate::routes::chat_compose::SendBody {
        body: c.body,
        formatted: c.formatted,
        plain: c.plain,
        mentions: c.mentions,
        room_mention: false,
        reply_to: None,
        thread: Some(root.to_string()),
        also_in_room: false,
    };
    let content = crate::routes::chat_compose::content(&b)?;
    let reply = Reply { event_id: event_id(root).map_err(AppError::BadRequest)?, enforce_thread: EnforceThread::Threaded(ReplyWithinThread::No), add_mentions: AddMentions::No };
    let full = room.make_reply_event(content, reply).await.map_err(|e| {
        tracing::debug!(error = %e, "Boards: comment thread root");
        AppError::NotFound("The card's comment thread was not found".to_string())
    })?;
    let mut v = serde_json::to_value(&full).map_err(|e| AppError::InternalError(e.to_string()))?;
    if c.agent {
        v[comments::VIA_KEY] = json!("agent");
    }
    let sent = room.send_raw("m.room.message", v).await.map_err(|e| AppError::ServiceUnavailable(format!("The comment was not sent: {e}")))?;
    Ok(sent.response.event_id.to_string())
}

/// The events of one thread (newest first), at most `max`; `false`: the
/// read failed part way.
async fn thread_events(room: &Room, root: &str, max: usize) -> (Vec<Value>, bool) {
    let Ok(root) = event_id(root) else { return (Vec::new(), false) };
    let mut out = Vec::new();
    let mut whole = true;
    let mut from: Option<String> = None;
    loop {
        let opts = RelationsOptions {
            from: from.clone(),
            dir: Direction::Backward,
            limit: Some(UInt::from(PAGE)),
            include_relations: IncludeRelations::RelationsOfType(RelationType::Thread),
            recurse: false,
        };
        let page = match room.relations(root.clone(), opts).await {
            Ok(p) => p,
            Err(e) => {
                tracing::debug!(error = %e, "Boards: a card's comments not read");
                whole = false;
                break;
            }
        };
        for ev in &page.chunk {
            if let Ok(v) = serde_json::from_str::<Value>(ev.raw().json().get()) {
                out.push(v);
            }
        }
        from = page.next_batch_token;
        if from.is_none() || page.chunk.is_empty() || out.len() >= max {
            break;
        }
    }
    out.truncate(max);
    (out, whole)
}

/// A card's comments (every root's thread), oldest first, in the shape of
/// the chat's timeline messages plus `mentions`, `via` and `root`; `false`:
/// a thread could not be read whole.
pub async fn read_comments(c: &UserClient, room: &Room, roots: &[String]) -> (Vec<Value>, bool) {
    let own = c.client.user_id().map(|u| u.to_string()).unwrap_or_default();
    let mut events = Vec::new();
    let mut whole = true;
    for r in roots {
        let (got, ok) = thread_events(room, r, MAX_COMMENTS).await;
        whole &= ok;
        for v in got {
            events.push((r.clone(), v));
        }
    }
    events.sort_by_key(|(_, v)| v["origin_server_ts"].as_i64().unwrap_or(0));
    if events.len() > MAX_COMMENTS {
        events.drain(..events.len() - MAX_COMMENTS);
    }
    let mut names: std::collections::HashMap<String, (String, Option<String>)> = std::collections::HashMap::new();
    let mut out = Vec::with_capacity(events.len());
    for (root, v) in events {
        let sender = v["sender"].as_str().unwrap_or_default().to_string();
        if !names.contains_key(&sender) {
            let n = c.meta.sender_name(room, &sender).await;
            let a = c.meta.sender_avatar(room, &sender).await;
            names.insert(sender.clone(), (n, a));
        }
        let (name, avatar) = names.get(&sender).cloned().unwrap_or_default();
        out.push(comment_json(c, &v, &root, &sender, name, avatar, sender == own));
    }
    (out, whole)
}

fn comment_json(c: &UserClient, v: &Value, root: &str, sender: &str, name: String, avatar: Option<String>, own: bool) -> Value {
    let kind_of = v["type"].as_str().unwrap_or_default();
    let mut content = v["content"].clone();
    c.meta.vet_content(sender, &mut content);
    let (shown, media) = if kind_of == "m.room.encrypted" {
        (json!({ "kind": "utd" }), Value::Null)
    } else {
        match message_shown(&content) {
            Some(s) => {
                let media = s.msgtype.as_deref().filter(|t| MEDIA_TYPES.contains(t)).and_then(|t| crate::matrix::media::media_info(t, &content)).unwrap_or_default();
                (s.to_json(), media)
            }
            None => (json!({ "kind": "redacted" }), Value::Null),
        }
    };
    json!({
        "event_id": v["event_id"],
        "sender": sender,
        "sender_name": name,
        "sender_avatar": avatar,
        "own": own,
        "ts": v["origin_server_ts"],
        "kind": shown["kind"],
        "body": shown["body"],
        "formatted": shown["formatted"],
        "msgtype": shown["msgtype"],
        "filename": shown["filename"],
        "media": media,
        "mentions": comments::mentions(&content),
        "via": content[comments::VIA_KEY].as_str().filter(|v| *v == "agent"),
        "root": root,
    })
}

/// One chain of a card's state events, newest event `newest` first read,
/// returned oldest first; `true` when it reaches the first event.
async fn chain(room: &Room, newest: Option<String>) -> (Vec<Step>, bool) {
    let mut steps = Vec::new();
    let mut next = newest;
    let mut complete = false;
    while let Some(id) = next.take() {
        if steps.len() >= MAX_HISTORY {
            break;
        }
        let Ok(eid) = event_id(&id) else { break };
        let ev = match room.load_or_fetch_event(&eid, None).await {
            Ok(e) => e,
            Err(e) => {
                tracing::debug!(error = %e, "Boards: a card's history cut short");
                break;
            }
        };
        let Ok(v) = serde_json::from_str::<Value>(ev.raw().json().get()) else { break };
        steps.push(Step {
            event_id: id,
            sender: v["sender"].as_str().unwrap_or_default().to_string(),
            ts: v["origin_server_ts"].as_i64().unwrap_or(0),
            content: v["content"].clone(),
        });
        next = v["unsigned"]["replaces_state"].as_str().map(str::to_string);
        if next.is_none() {
            complete = true;
        }
    }
    steps.reverse();
    (steps, complete)
}

/// What happened to a card, oldest first ([`comments::history`]), with
/// the senders' names.
pub async fn read_history(c: &UserClient, room: &Room, pool: &db::pool::DbPoolManager, user: &str, at: &CardAt) -> Result<Vec<Value>, String> {
    let (list, card) = (at.list_id, at.card.clone());
    let (content_event, place_event, board): (Option<String>, Option<String>, Option<String>) = db::pool::with_user_db(pool, user, move |conn| {
        conn.query_row(
            "SELECT c.content_event, c.place_event, l.board FROM board_cards c JOIN task_lists l ON l.id = c.list_id WHERE c.list_id = ?1 AND c.card_id = ?2",
            rusqlite::params![list, card],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .map_err(|e| e.to_string())
    })
    .await?;
    let (content, complete) = chain(room, content_event).await;
    let (place, _) = chain(room, place_event).await;
    let mut out = comments::history(&content, complete, &place, &Board::read(board.as_deref()));
    let mut names: std::collections::HashMap<String, String> = std::collections::HashMap::new();
    for e in &mut out {
        let s = e["sender"].as_str().unwrap_or_default().to_string();
        if !names.contains_key(&s) {
            names.insert(s.clone(), c.meta.sender_name(room, &s).await);
        }
        e["sender_name"] = json!(names.get(&s));
    }
    Ok(out)
}

// ---------------------------------------------------------------------------
// Live: roots, comments and notifications
// ---------------------------------------------------------------------------

/// What the board worker passes along with a board room's event.
pub struct Live<'a> {
    pub room: &'a Room,
    pub pool: &'a std::sync::Arc<db::pool::DbPoolManager>,
    pub bus: &'a std::sync::Arc<EventBus>,
    pub user: &'a str,
    pub list: i64,
}

pub(super) async fn display_name(room: &Room, who: &str) -> String {
    let name = match OwnedUserId::try_from(who) {
        Ok(u) => room.get_member_no_sync(&u).await.ok().flatten().and_then(|m| m.display_name().map(str::to_string)),
        Err(_) => None,
    };
    name.filter(|n| !n.trim().is_empty()).unwrap_or_else(|| who.to_string())
}

fn recent(v: &Value) -> bool {
    v["origin_server_ts"].as_i64().is_some_and(|ts| ts >= now_ms() - NOTIFY_RECENT_MS)
}

/// What [`notify`] did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Told {
    /// Told.
    Yes,
    /// Held back by the per-member limit: a board at level `all` bundles it.
    Held,
    /// Not told (the board's notifications are off, or it was told before).
    No,
}

/// Tell the user (once per event, when the board's notifications are on):
/// a `TaskNotify` for the open Rave, and a push.
async fn notify(l: &Live<'_>, event: &str, task: &str, title: &str, reason: Reason, by: &str, preview: Option<String>) -> Told {
    let (list, ev) = (l.list, event.to_string());
    let ok = db::pool::with_user_db(l.pool, l.user, move |conn| Ok(comments::notify_enabled(conn, list)? && comments::first_notice(conn, &ev, now_ms())?)).await;
    if !matches!(ok, Ok(true)) {
        return Told::No;
    }
    // One per member per board a minute: a burst is not a burst of pushes.
    let key = format!("{}:{}:{by}", l.user, l.list);
    if !NOTIFIED.lock().unwrap_or_else(|e| e.into_inner()).allow(&key, now_ms()) {
        tracing::debug!(list = l.list, "Boards: a notification held back (the member's last one was a moment ago)");
        return Told::Held;
    }
    let name = display_name(l.room, by).await;
    let preview = preview.map(|p| crate::calendar::ics::clip_chars(p.trim(), PREVIEW_CHARS)).filter(|p| !p.is_empty());
    tracing::info!(user = %&l.user[..l.user.len().min(8)], list, reason = reason.as_str(), "Boards: the user notified");
    l.bus
        .publish(
            l.user,
            MailEvent::TaskNotify { list_id: l.list, task_id: task.to_string(), reason: reason.as_str().to_string(), by: name.clone(), title: title.to_string(), preview: preview.clone(), summary: None },
        )
        .await;
    if let Some(push) = crate::web_push::global() {
        let card = crate::calendar::ics::clip_chars(title.trim(), 80);
        let (head, body) = match reason {
            Reason::Assigned => (format!("{name} assigned you a card"), card),
            Reason::Comment => (format!("{name} commented on \u{201c}{card}\u{201d}"), preview.unwrap_or_default()),
            Reason::Mention => (format!("{name} mentioned you on \u{201c}{card}\u{201d}"), preview.unwrap_or_default()),
        };
        if let Err(e) = push.push_task(l.user, l.list, task, &head, &body).await {
            tracing::warn!(error = %e, "Boards: task push failed");
        }
    }
    Told::Yes
}

/// What Rave held of a card before one of its events went into the
/// projection ([`held`]).
pub struct Held {
    /// The user's Matrix ID on the board.
    me: String,
    /// Who the card was assigned to.
    assignees: Vec<String>,
    /// The card's content and place as held (`{}`: none).
    content: Value,
    place: Value,
    /// The board is at level `all`.
    all: bool,
}

/// Before a card's content or place event goes into the projection: what
/// the user is to be told about needs the card as it was. `None` when
/// nothing can come of it (the user's own change, not an agent's, or the
/// board's notifications off).
pub async fn held(l: &Live<'_>, v: &Value, own: bool) -> Option<Held> {
    let card = v["state_key"].as_str()?.to_string();
    let agent = crate::tasks::digest::by_agent(&v["content"]);
    if own && !agent {
        return None;
    }
    let list = l.list;
    db::pool::with_user_db(l.pool, l.user, move |conn| {
        use rusqlite::OptionalExtension;
        let level = comments::notify_level(conn, list)?;
        if level == comments::Level::Off || (own && level != comments::Level::All) {
            return Ok(None);
        }
        let me = shared::room(conn, list)?.map(|r| r.user_id).unwrap_or_default();
        let row: Option<(String, String)> = conn
            .query_row("SELECT content_json, place_json FROM board_cards WHERE list_id = ?1 AND card_id = ?2", rusqlite::params![list, card], |r| Ok((r.get(0)?, r.get(1)?)))
            .optional()
            .map_err(|e| e.to_string())?;
        let (content, place) = row.unwrap_or_default();
        let read = |s: &str| serde_json::from_str::<Value>(s).unwrap_or_else(|_| json!({}));
        let content = read(&content);
        let assignees = match shared::read_card(&content) {
            shared::CardRead::Card(f) => f.assignees,
            _ => Vec::new(),
        };
        Ok(Some(Held { me, assignees, place: read(&place), content, all: level == comments::Level::All }))
    })
    .await
    .ok()
    .flatten()
}

/// After a card's content or place event went in (`held`: [`held`]
/// before): the user is told when someone else assigned the card to them,
/// and on a board at level `all` the change goes into its bundle.
pub async fn on_card_event(l: &Live<'_>, v: &Value, held: Held) {
    let (Some(card), Some(event), Some(sender), Some(kind)) = (v["state_key"].as_str(), v["event_id"].as_str(), v["sender"].as_str(), v["type"].as_str()) else { return };
    if !recent(v) {
        return;
    }
    // Assigned to the user: told on its own; the bundle has it only when
    // the per-member limit held that back.
    let mut told = None;
    if let (shared::CARD_EVENT, shared::CardRead::Card(after)) = (kind, shared::read_card(&v["content"]))
        && comments::newly_assigned(&held.me, sender, &held.assignees, &after.assignees)
    {
        let (list, card) = (l.list, card.to_string());
        if let Ok(Some(task)) = db::pool::with_user_db(l.pool, l.user, move |conn| Ok(comments::card_people(conn, list, &card)?.map(|h| h.task_id))).await {
            told = Some(notify(l, event, &task, &after.title, Reason::Assigned, sender, None).await);
        }
    }
    if held.all && matches!(told, None | Some(Told::Held)) {
        let Some(change) = crate::tasks::digest::card_change(kind, &held.content, &held.place, &v["content"]) else { return };
        let label = super::board_digest::label_of(&v["content"], &held.content);
        super::board_digest::note(l, event, sender, crate::tasks::digest::by_agent(&v["content"]), change, card, label).await;
    }
}

/// A comment in a board room (also one not decrypted yet: its thread
/// relation is in the clear) goes into the card's count.
pub async fn index_live(l: &Live<'_>, v: &Value) {
    let (Some(event), Some(root), Some(ts)) = (v["event_id"].as_str(), comments::thread_of(&v["content"]), v["origin_server_ts"].as_i64()) else { return };
    let (list, event) = (l.list, event.to_string());
    let r = db::pool::with_user_db(l.pool, l.user, move |conn| match comments::card_of_root(conn, list, &root)? {
        Some(card) => comments::index_reply(conn, list, &card, Some(&root), &event, ts),
        None => Ok(()),
    })
    .await;
    if let Err(e) = r {
        tracing::debug!(error = %e, "Boards: a comment not counted");
    }
}

/// A message in a board room: a root notice is noted, a comment makes the
/// browser read the card's comments again and may notify the user.
pub async fn on_message(l: &Live<'_>, v: &Value, own: bool) {
    let content = &v["content"];
    let Some(event) = v["event_id"].as_str() else { return };
    if let Some(card) = comments::root_card(content) {
        // Only a member's notice for a card the board has, not one inside a
        // thread (or any other relation); a card keeps few roots.
        let in_thread = content.get("m.relates_to").is_some();
        let sender = v["sender"].as_str().unwrap_or_default();
        let level = super::boards::member_level(l.room, sender).await;
        let (list, root) = (l.list, event.to_string());
        let _ = db::pool::with_user_db(l.pool, l.user, move |conn| comments::accept_root(conn, list, &root, &card, level, in_thread)).await;
        return;
    }
    let Some(root) = comments::thread_of(content) else { return };
    index_live(l, v).await;
    let (list, root2) = (l.list, root.clone());
    let found = db::pool::with_user_db(l.pool, l.user, move |conn| {
        let Some(card) = comments::card_of_root(conn, list, &root2)? else { return Ok(None) };
        let me = shared::room(conn, list)?.map(|r| r.user_id).unwrap_or_default();
        Ok(comments::card_people(conn, list, &card)?.map(|p| (me, card.clone(), p)))
    })
    .await;
    let Ok(Some((me, card_id, card))) = found else { return };
    refetch_comments(l, &card.task_id).await;
    let sender = v["sender"].as_str().unwrap_or_default();
    if content["m.relates_to"]["rel_type"] != "m.replace" {
        note_comment(l, v, &root, sender).await;
    }
    // The user's own comments are never told; their agent's go into a
    // bundle (board at level `all`).
    let agent = crate::tasks::digest::by_agent(content);
    if (own && !agent) || !recent(v) || content["m.relates_to"]["rel_type"] == "m.replace" {
        return;
    }
    let mut told = None;
    if let Some(reason) = comments::comment_reason(&me, sender, &comments::mentions(content), &card.assignees, card.created_by.as_deref()) {
        let preview = message_shown(content).and_then(|s| match s.kind {
            "media" => s.filename.or(s.body),
            _ => s.body,
        });
        told = Some(notify(l, event, &card.task_id, &card.title, reason, sender, preview).await);
    }
    if matches!(told, None | Some(Told::Held)) {
        super::board_digest::note(l, event, sender, agent, crate::tasks::digest::Change::Commented, &card_id, String::new()).await;
    }
}

/// Someone else's comment (or an agent's with the user's account) marks its
/// card as changed since the user last looked (`crate::tasks::seen`); the
/// board's counts load again.
async fn note_comment(l: &Live<'_>, v: &Value, root: &str, sender: &str) {
    let (Some(event), Some(ts)) = (v["event_id"].as_str(), v["origin_server_ts"].as_i64()) else { return };
    let agent = v["content"][comments::VIA_KEY].as_str() == Some("agent");
    let (list, root, event, sender, live) = (l.list, root.to_string(), event.to_string(), sender.to_string(), recent(v));
    let noted = db::pool::with_user_db(l.pool, l.user, move |conn| {
        let Some(card) = comments::card_of_root(conn, list, &root)? else { return Ok(false) };
        crate::tasks::seen::note_comment(conn, list, &card, crate::tasks::seen::Comment { event_id: &event, sender: &sender, agent, ts, live })
    })
    .await;
    if matches!(noted, Ok(true)) {
        let ev = MailEvent::BoardUpdate { list_id: l.list, kind: "changed".into(), cards: Vec::new(), by: None, column: None, title: None, joined: false };
        l.bus.publish(l.user, ev).await;
    }
}

/// Make the browser read a card's comments again: at once, or (in a burst)
/// once at the end of [`REFETCH_GAP_MS`].
async fn refetch_comments(l: &Live<'_>, task: &str) {
    let key = format!("{}:{task}", l.user);
    let event = || MailEvent::BoardUpdate { list_id: l.list, kind: "comments".into(), cards: vec![task.to_string()], by: None, column: None, title: None, joined: false };
    let gate = REFETCH.lock().unwrap_or_else(|e| e.into_inner()).admit(&key, now_ms());
    match gate {
        comments::Gate::Now => l.bus.publish(l.user, event()).await,
        comments::Gate::Later(ms) => {
            let (bus, user, ev) = (l.bus.clone(), l.user.to_string(), event());
            tokio::spawn(async move {
                tokio::time::sleep(std::time::Duration::from_millis(ms.max(0) as u64)).await;
                REFETCH.lock().unwrap_or_else(|e| e.into_inner()).fired(&key, now_ms());
                bus.publish(&user, ev).await;
            });
        }
        comments::Gate::Skip => {}
    }
}

/// Tries to decrypt a comment that came encrypted (its room key had not
/// arrived yet) a few times over a minute, and handles it as
/// [`on_message`] once it is.
pub fn retry_encrypted(room: Room, pool: std::sync::Arc<db::pool::DbPoolManager>, bus: std::sync::Arc<EventBus>, user: String, list: i64, v: Value, own: bool) {
    let Some(id) = v["event_id"].as_str().and_then(|e| event_id(e).ok()) else { return };
    tokio::spawn(async move {
        for wait in [2u64, 5, 15, 40] {
            tokio::time::sleep(std::time::Duration::from_secs(wait)).await;
            let Ok(ev) = room.event(&id, None).await else { continue };
            let Ok(dec) = serde_json::from_str::<Value>(ev.raw().json().get()) else { continue };
            if dec["type"] == "m.room.message" {
                let l = Live { room: &room, pool: &pool, bus: &bus, user: &user, list };
                on_message(&l, &dec, own).await;
                return;
            }
        }
        tracing::debug!(list, "Boards: a comment stayed undecryptable");
    });
}
