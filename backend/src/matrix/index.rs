//! Chat search: decrypted chat messages and the text of files posted in
//! chats into the user's chat index ([`crate::search::chat`]), for every
//! account a user has (main and external), encrypted rooms included.
//!
//! - **Live:** every timeline event sync delivers (after the SDK decrypted
//!   it) is indexed; an edit replaces the message's text, a redaction
//!   deletes it. Writes are batched (a second, or 500 events).
//! - **Not decryptable yet:** noted in `chat_index_utd` with its Megolm
//!   session; when a room key for that session arrives (from another
//!   device, or the key backup) the event is fetched again and indexed.
//!   Due ones are also retried with backoff. Ciphertext is never indexed.
//! - **History:** a background job pages backwards through every joined
//!   room (newest activity first) to the start of its history, storing the
//!   next page's token in `chat_index_rooms` after each page, so it resumes
//!   after a restart. At most [`BACKFILL_SLOTS`] pages are read at once over
//!   all users, with a pause between pages, so live sync and mail go first.
//! - **Catch-up:** sliding sync sends only the latest events of a room that
//!   is not open, so a burst of messages reaches the live handler in part.
//!   Once its history is read, a room whose activity is newer than what was
//!   read is read again from its newest event down to there (every 30 s at
//!   most, [`CATCH_UP_PAGES`] pages).
//! - **Files:** files whose type and size Rave's readers, the built-in OCR or Tika take
//!   (the mail attachment rules, `search::extract`; images only with OCR)
//!   are noted in `chat_index_files`, downloaded (and decrypted) and read one
//!   at a time, with the same backoff as mail attachments; while Tika is
//!   down, those only Tika reads wait.

use std::collections::HashMap;
use std::sync::{Arc, LazyLock, OnceLock};
use std::time::Duration;

use futures::StreamExt;
use matrix_sdk::event_handler::RawEvent;
use matrix_sdk::media::{MediaFormat, MediaRequestParameters};
use matrix_sdk::room::MessagesOptions;
use matrix_sdk::ruma::api::error::ErrorKind;
use matrix_sdk::ruma::events::AnySyncTimelineEvent;
use matrix_sdk::ruma::{EventId, RoomId};
use matrix_sdk::{Client, Room, RoomState};
use serde_json::Value;
use tokio::sync::{mpsc, Notify, Semaphore};

use super::rooms::{self, RoomMeta};
use super::{short, Account};
use crate::db::{self, chat_index, chat_kept};
use crate::search::chat::{ChatDoc, Removal, MAX_BODY};
use crate::search::engine::SearchEngine;

/// Pages of history read at once, over all users.
const BACKFILL_SLOTS: usize = 2;
/// Events asked for per page.
const PAGE_SIZE: u32 = 100;
/// Pause between two pages of one user.
const PAGE_PAUSE: Duration = Duration::from_millis(500);
/// When every room is done: look for new rooms and activity this often.
const ROOM_SWEEP: Duration = Duration::from_secs(30);
/// Most pages read to catch a room up.
const CATCH_UP_PAGES: usize = 10;
/// `user_meta` key (with the account) set once the HEIC/HEIF pictures
/// indexed before Rave read them are queued (#102).
const HEIC_QUEUED: &str = "chat_heic_queued:";
/// Longest wait for one page or one event.
const REQUEST_TIMEOUT: Duration = Duration::from_secs(60);
/// Most events written in one commit, and longest wait to gather them.
const BATCH_MAX: usize = 500;
const BATCH_WAIT: Duration = Duration::from_secs(1);
/// Undecrypted messages and files are looked at again this often.
const RETRY_SWEEP: Duration = Duration::from_secs(15 * 60);
/// Longest wait for a file download.
const DOWNLOAD_TIMEOUT: Duration = Duration::from_secs(120);
/// Times a room's history is started over (its token refused) before it
/// counts as read.
const MAX_RESTARTS: u32 = 3;
/// Empty pages in a row (all events filtered out) before a room's history
/// counts as read.
const MAX_EMPTY_PAGES: u32 = 50;

static ENGINE: OnceLock<Arc<SearchEngine>> = OnceLock::new();
static DB: OnceLock<Arc<db::pool::DbPoolManager>> = OnceLock::new();
static SLOTS: LazyLock<Semaphore> = LazyLock::new(|| Semaphore::new(BACKFILL_SLOTS));
/// Per `user|account`: raised when the account is forgotten, so that the
/// writes of its stopped indexer (a blocking write cannot be aborted) do
/// not land after [`forget`].
static GENERATIONS: LazyLock<std::sync::Mutex<HashMap<String, u64>>> = LazyLock::new(Default::default);
/// Per `user|account`: the chat index epoch ([`SearchEngine::chat_epoch`])
/// whose history reading was started.
static EPOCHS: LazyLock<std::sync::Mutex<HashMap<String, u64>>> = LazyLock::new(Default::default);

fn generation(user: &str, account: &str) -> u64 {
    GENERATIONS.lock().unwrap_or_else(|e| e.into_inner()).get(&format!("{user}|{account}")).copied().unwrap_or(0)
}

/// Set at startup (main), before clients start.
pub fn init(engine: Arc<SearchEngine>, db: Arc<db::pool::DbPoolManager>) {
    let _ = ENGINE.set(engine);
    let _ = DB.set(db);
}

fn now_secs() -> i64 {
    (super::now_ms() / 1000) as i64
}

/// The kept (deleted) messages among `event_ids` of one of the user's
/// accounts, by ID (empty when chat search is not set up).
pub async fn kept_for(user: &str, account: Account, event_ids: Vec<String>) -> HashMap<String, chat_kept::Kept> {
    let Some(db) = DB.get() else { return HashMap::new() };
    if event_ids.is_empty() {
        return HashMap::new();
    }
    let a = account.as_str();
    db::pool::with_user_db(db, user, move |c| chat_kept::for_events(c, a, &event_ids)).await.unwrap_or_else(|e| {
        tracing::warn!(user = %short(user), error = %e, "Chat: kept messages unreadable");
        HashMap::new()
    })
}

/// A file message's noted content (see `db::chat_kept`), for a message
/// whose own content the homeserver pruned.
pub async fn kept_media(user: &str, account: Account, event_id: &str) -> Option<Value> {
    let db = DB.get()?;
    let (a, id) = (account.as_str(), event_id.to_string());
    let json = db::pool::with_user_db(db, user, move |c| chat_kept::media(c, a, &id)).await.ok().flatten()?;
    serde_json::from_str(&json).ok()
}

/// What an event means for the index.
#[derive(Debug, Clone, PartialEq)]
pub enum Parsed {
    Message(Message),
    /// Delete this message (redacted, or the target of a redaction).
    Delete(Deletion),
    /// Could not be decrypted (yet).
    Utd { event_id: String, session_id: String },
    Skip,
}

/// A deletion: of which message, by whom (empty: not known), and whether a
/// disappearing-message timer did it.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Deletion {
    pub target: String,
    pub by: String,
    pub disappeared: bool,
    /// When (ms; 0: not known).
    pub at: i64,
}

impl Deletion {
    fn new(target: impl Into<String>, redaction: &Value) -> Self {
        let content = &redaction["content"];
        // mautrix bridgev2 (bridgev2/viewlimited.go `sendDisappearRedaction`)
        // redacts as its bot with this reason when a timer runs out, and
        // marks a viewed view-once message.
        let disappeared = content["reason"].as_str() == Some("Message disappeared")
            || redaction["reason"].as_str() == Some("Message disappeared")
            || content["com.beeper.view_limited"] == true;
        Deletion {
            target: target.into(),
            by: redaction["sender"].as_str().unwrap_or_default().to_string(),
            disappeared,
            at: redaction["origin_server_ts"].as_i64().unwrap_or(0),
        }
    }

    fn unknown(target: impl Into<String>) -> Self {
        Deletion { target: target.into(), ..Default::default() }
    }
}

/// A message's facts, before the room's names are looked up.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Message {
    /// The message's event ID (an edit's target).
    pub event_id: String,
    /// The event's own ID (the edit's, for an edit).
    pub source: String,
    pub sender: String,
    pub ts: i64,
    pub msgtype: String,
    pub body: String,
    pub filename: String,
    pub is_edit: bool,
    /// A file for Tika: (mimetype, size).
    pub file: Option<(String, u64)>,
    /// A file message's content (JSON), noted in case it is deleted (see
    /// `db::chat_kept`).
    pub media: Option<String>,
}

/// `<mx-reply>…</mx-reply>` (the quoted message of a reply) taken out.
fn strip_mx_reply(html: &str) -> String {
    match (html.find("<mx-reply>"), html.find("</mx-reply>")) {
        (Some(s), Some(e)) if e > s => format!("{}{}", &html[..s], &html[e + "</mx-reply>".len()..]),
        _ => html.to_string(),
    }
}

/// A reply's plain-text fallback (`> <@who> quoted` lines, then a blank
/// line) taken out.
fn strip_reply_fallback(body: &str) -> String {
    if !body.starts_with("> ") {
        return body.to_string();
    }
    let rest: Vec<&str> = body.lines().skip_while(|l| l.starts_with('>')).collect();
    rest.join("\n").trim_start_matches('\n').to_string()
}

/// The text of a message content: the formatted body as text when there
/// is one, else `body`; reply quotes left out.
pub fn plain_text(content: &Value) -> String {
    let (body, _, formatted) = rooms::content_fields(content);
    if let Some(html) = formatted {
        let text = crate::snippet::html_to_text(&strip_mx_reply(&html));
        let text = text.trim();
        if !text.is_empty() {
            return rooms::cap(text, MAX_BODY);
        }
    }
    let body = body.unwrap_or_default();
    if content["m.relates_to"]["m.in_reply_to"].is_object() { strip_reply_fallback(&body) } else { body }
}

/// What a file message needs to be shown again (its type, name, file and
/// details), as JSON; a reply's or thread's relations are left out.
fn media_content(content: &Value) -> Option<String> {
    let mut out = serde_json::Map::new();
    for key in ["msgtype", "body", "filename", "url", "file", "info", "org.matrix.msc3245.voice"] {
        if let Some(v) = content.get(key) {
            out.insert(key.to_string(), v.clone());
        }
    }
    (out.contains_key("url") || out.contains_key("file")).then(|| Value::Object(out).to_string())
}

/// What an event (as JSON, decrypted when it could be) means for the index.
pub fn parse_event(ev: &Value) -> Parsed {
    let event_id = ev["event_id"].as_str().unwrap_or_default().to_string();
    if event_id.is_empty() {
        return Parsed::Skip;
    }
    let source = event_id.clone();
    match ev["type"].as_str().unwrap_or_default() {
        "m.room.encrypted" => Parsed::Utd { event_id, session_id: ev["content"]["session_id"].as_str().unwrap_or_default().to_string() },
        "m.room.redaction" => {
            match ev["redacts"].as_str().or_else(|| ev["content"]["redacts"].as_str()) {
                Some(target) => Parsed::Delete(Deletion::new(target, ev)),
                None => Parsed::Skip,
            }
        }
        "m.room.message" => {
            if ev["unsigned"]["redacted_because"].is_object() {
                return Parsed::Delete(Deletion::new(event_id, &ev["unsigned"]["redacted_because"]));
            }
            let content = &ev["content"];
            let relates = &content["m.relates_to"];
            let (target, shown_content, is_edit) = if relates["rel_type"] == "m.replace" {
                match relates["event_id"].as_str() {
                    Some(t) => (t.to_string(), &content["m.new_content"], true),
                    None => return Parsed::Skip,
                }
            } else {
                (event_id, content, false)
            };
            let Some(shown) = rooms::message_shown(shown_content) else {
                // No msgtype: redacted (or a verification request).
                return if is_edit { Parsed::Skip } else { Parsed::Delete(Deletion::unknown(target)) };
            };
            let msgtype = shown.msgtype.clone().unwrap_or_default();
            let body = match shown.kind {
                "media" => shown.body.map(|_| plain_text(shown_content)).unwrap_or_default(),
                _ => plain_text(shown_content),
            };
            let file = (shown.kind == "media" && !is_edit).then(|| {
                let info = &shown_content["info"];
                (info["mimetype"].as_str().unwrap_or_default().to_string(), info["size"].as_u64().unwrap_or(0))
            });
            // An edit's file too: a placeholder the bridge later edits into
            // the file (Chat files lists it; only the message's own is noted
            // for keeping).
            let media = (shown.kind == "media").then(|| media_content(shown_content)).flatten();
            Parsed::Message(Message {
                event_id: target,
                source,
                sender: ev["sender"].as_str().unwrap_or_default().to_string(),
                ts: ev["origin_server_ts"].as_i64().unwrap_or(0),
                msgtype,
                body,
                filename: shown.filename.unwrap_or_default(),
                is_edit,
                file,
                media,
            })
        }
        _ => Parsed::Skip,
    }
}

/// A deleted message's kept row, from its index copy.
fn kept_row(d: ChatDoc, by: String, disappeared: bool, now: i64) -> chat_kept::Kept {
    chat_kept::Kept {
        account: d.account,
        event_id: d.event_id,
        room_id: d.room,
        room_name: d.room_name,
        network: d.network,
        sender: d.sender,
        sender_name: d.sender_name,
        ts: d.ts,
        msgtype: d.msgtype,
        body: d.body,
        filename: d.filename,
        media: None,
        kind: if disappeared { chat_kept::KIND_DISAPPEARED } else { chat_kept::KIND_DELETED }.to_string(),
        deleted_by: by,
        deleted_at: now,
    }
}

/// A kept message as an index document.
pub fn kept_doc(k: chat_kept::Kept) -> ChatDoc {
    ChatDoc {
        account: k.account,
        room: k.room_id,
        room_name: k.room_name,
        network: k.network,
        event_id: k.event_id,
        sender: k.sender,
        sender_name: k.sender_name,
        own: false,
        ts: k.ts,
        msgtype: k.msgtype,
        body: k.body,
        filename: k.filename,
        file_text: None,
        content_ts: k.ts,
        media: k.media.unwrap_or_default(),
        ..Default::default()
    }
}

/// One change for the index.
enum Op {
    /// `source`: the event it came from (an edit's own ID).
    Upsert { doc: Box<ChatDoc>, file: Option<(String, u64)>, source: String, media: Option<String> },
    /// `by_other`: someone other than the user deleted it (kept when the
    /// user asked for that).
    Delete { room: String, event_id: String, by: String, by_other: bool, disappeared: bool, at: i64 },
    Utd { room: String, event_id: String, session_id: String },
}

fn allowed_in_history(histories: &HashMap<String, super::history::Visibility>, op: &Op) -> bool {
    let (room, target, source) = match op {
        Op::Upsert { doc, source, .. } => (&doc.room, &doc.event_id, Some(source.as_str())),
        Op::Delete { room, event_id, .. } | Op::Utd { room, event_id, .. } => (room, event_id, None),
    };
    let history = histories.get(room);
    super::history::visible(history, Some(target)) && source.is_none_or(|event| super::history::visible(history, Some(event)))
}

/// One account's indexer.
struct Indexer {
    user: String,
    account: Account,
    client: Client,
    meta: Arc<RoomMeta>,
    engine: Arc<SearchEngine>,
    db: Arc<db::pool::DbPoolManager>,
    files_wake: Notify,
    /// The account's [`generation`] when it started: writes stop once it
    /// changes.
    generation: u64,
}

/// Start indexing one client: event handlers on it and the background
/// tasks (to abort when the client stops).
pub fn spawn(client: &Client, meta: Arc<RoomMeta>, user: &str, account: Account) -> Vec<tokio::task::JoinHandle<()>> {
    let (Some(engine), Some(db)) = (ENGINE.get().cloned(), DB.get().cloned()) else {
        return Vec::new();
    };
    let ix = Arc::new(Indexer {
        user: user.to_string(),
        account,
        client: client.clone(),
        meta,
        engine,
        db,
        files_wake: Notify::new(),
        generation: generation(user, account.as_str()),
    });
    let (tx, rx) = mpsc::channel::<(Room, String, Parsed)>(1024);
    {
        let (tx, ix) = (tx.clone(), ix.clone());
        client.add_event_handler(move |ev: AnySyncTimelineEvent, room: Room, raw: RawEvent| {
            let (tx, ix) = (tx.clone(), ix.clone());
            async move {
                // Board rooms' notices are not chat (crate::matrix::boards),
                // nor are a bridge's in its management room.
                if super::boards::is_board(&room) || ix.meta.bridge_room(&room).await.is_some() {
                    return;
                }
                let Ok(v) = serde_json::from_str::<Value>(raw.get()) else { return };
                let parsed = parse_event(&v);
                if parsed != Parsed::Skip && tx.try_send((room, ev.event_id().to_string(), parsed)).is_err() {
                    tracing::warn!("Chat index: live queue full; catch-up will check the room");
                }
            }
        });
    }
    let mut tasks = Vec::new();
    {
        let ix = ix.clone();
        tasks.push(tokio::spawn(async move { ix.live(rx).await }));
    }
    {
        let ix = ix.clone();
        tasks.push(tokio::spawn(async move { ix.backfill().await }));
    }
    {
        let ix = ix.clone();
        tasks.push(tokio::spawn(async move { ix.retry_undecrypted().await }));
    }
    {
        let ix = ix.clone();
        tasks.push(tokio::spawn(async move { ix.files().await }));
    }
    tasks
}

impl Indexer {
    fn acct(&self) -> &'static str {
        self.account.as_str()
    }

    /// Whether the account was not forgotten since this indexer started.
    fn current(&self) -> impl Fn() -> bool + Send + 'static {
        let (user, account, generation_then) = (self.user.clone(), self.acct(), self.generation);
        move || generation(&user, account) == generation_then
    }

    /// The chat index was made new (an upgrade with other fields): read
    /// this account's history again, once per new index.
    async fn restart_if_new_index(&self) {
        let epoch = self.engine.chat_epoch(&self.user);
        let key = format!("{}|{}", self.user, self.acct());
        if EPOCHS.lock().unwrap_or_else(|e| e.into_inner()).get(&key).copied().unwrap_or(0) == epoch {
            return;
        }
        let Some(identity) = self.client.user_id().map(ToString::to_string) else { return };
        let account = self.acct();
        let current = self.current();
        let restarted = db::pool::with_user_db(&self.db, &self.user, move |c| {
            if !current() { return Ok(()) }
            let tx = db::write_tx(c).map_err(|e| e.to_string())?;
            chat_index::restart_account(&tx, account)?;
            super::history::reset_index(&tx, &identity)?;
            tx.commit().map_err(|e| e.to_string())
        })
        .await;
        match restarted {
            Ok(()) => {
                tracing::info!(user = %short(&self.user), account, "Chat index: new index; reading the chats' history again");
                EPOCHS.lock().unwrap_or_else(|e| e.into_inner()).insert(key, epoch);
                self.restore_kept().await;
            }
            Err(e) => tracing::warn!(user = %short(&self.user), error = %e, "Chat index: could not start reading history again"),
        }
    }

    /// Kept messages (others deleted them, the homeserver no longer has
    /// their text) back into a new index, so search finds them again.
    async fn restore_kept(&self) {
        let _guard = history_lock(&self.user, self.acct()).await;
        let account = self.acct();
        let rows = match db::pool::with_user_db(&self.db, &self.user, move |c| chat_kept::all(c, account)).await {
            Ok(r) if !r.is_empty() => r,
            Ok(_) => return,
            Err(e) => {
                tracing::warn!(user = %short(&self.user), error = %e, "Chat index: kept messages unreadable");
                return;
            }
        };
        let ids = rows.iter().map(|row| row.event_id.clone()).collect();
        let Ok(histories) = super::history::for_events(&self.user, &self.client, ids).await else { return };
        let docs: Vec<ChatDoc> = rows.into_iter().filter(|row| {
            super::history::visible(histories.get(&row.room_id), Some(&row.event_id))
        }).map(kept_doc).collect();
        let (engine, user, current) = (self.engine.clone(), self.user.clone(), self.current());
        let n = docs.len();
        match tokio::task::spawn_blocking(move || engine.open_chat_index(&user)?.apply_if(docs, &[], &current)).await {
            Ok(Ok(_)) => tracing::info!(user = %short(&self.user), account, kept = n, "Chat index: kept messages put back"),
            _ => tracing::warn!(user = %short(&self.user), account, "Chat index: could not put kept messages back"),
        }
    }

    /// Rooms the account has left or was removed from (a portal the bridge
    /// deleted and rebuilt): their messages leave the index, as hits there
    /// would lead nowhere. Rooms the client does not know yet are kept.
    async fn drop_left_rooms(&self) {
        let account = self.acct();
        let known = match db::pool::with_user_db(&self.db, &self.user, move |c| chat_index::rooms(c, account)).await {
            Ok(r) => r,
            Err(e) => {
                tracing::warn!(user = %short(&self.user), error = %e, "Chat index: rooms unreadable");
                return;
            }
        };
        // Left rooms, and bridge management rooms (indexed before Rave
        // knew them: their notices are not chat).
        let mut left: Vec<String> = Vec::new();
        for id in known {
            let Some(r) = <&RoomId>::try_from(id.as_str()).ok().and_then(|id| self.client.get_room(id)) else { continue };
            if matches!(r.state(), RoomState::Left | RoomState::Banned) || self.meta.bridge_room(&r).await.is_some() {
                left.push(id);
            }
        }
        for room in left {
            let (engine, u, r) = (self.engine.clone(), self.user.clone(), room.clone());
            let removed = tokio::task::spawn_blocking(move || engine.open_chat_index(&u)?.delete_room(account, &r)).await;
            if !matches!(removed, Ok(Ok(()))) {
                tracing::warn!(user = %short(&self.user), "Chat index: could not remove a left room's messages");
                continue;
            }
            if let Err(e) = db::pool::with_user_db(&self.db, &self.user, move |c| chat_index::clear_room(c, account, &room)).await {
                tracing::warn!(user = %short(&self.user), error = %e, "Chat index: could not clear a left room");
            }
        }
    }

    /// Live events, written in batches.
    async fn live(&self, mut rx: mpsc::Receiver<(Room, String, Parsed)>) {
        loop {
            let Some(first) = rx.recv().await else { return };
            let mut batch = vec![first];
            let until = tokio::time::Instant::now() + BATCH_WAIT;
            while batch.len() < BATCH_MAX {
                match tokio::time::timeout_at(until, rx.recv()).await {
                    Ok(Some(item)) => batch.push(item),
                    _ => break,
                }
            }
            let mut names = Names::default();
            let mut ops = Vec::new();
            for (room, event, parsed) in batch {
                let visible = super::history::refresh(&self.user, &room, self.acct(), Some(&event)).await.unwrap_or_else(|error| {
                    tracing::warn!(%error, "Chat index: could not verify live history");
                    false
                });
                if visible && let Some(op) = self.op(&room, parsed, &mut names).await {
                    ops.push(op);
                }
            }
            if let Err(e) = self.write(ops).await {
                tracing::warn!(user = %short(&self.user), error = %e, "Chat index: could not write new messages");
            }
        }
    }

    /// The change a parsed event makes, with the room's names looked up.
    async fn op(&self, room: &Room, parsed: Parsed, names: &mut Names) -> Option<Op> {
        let room_id = room.room_id().to_string();
        match parsed {
            Parsed::Skip => None,
            Parsed::Delete(d) => {
                let by_other = !d.by.is_empty() && !self.meta.is_own(&d.by) && self.client.user_id().is_none_or(|me| me.as_str() != d.by);
                Some(Op::Delete { room: room_id, event_id: d.target, by: d.by, by_other, disappeared: d.disappeared, at: d.at })
            }
            Parsed::Utd { event_id, session_id } => Some(Op::Utd { room: room_id, event_id, session_id }),
            Parsed::Message(m) => {
                let (room_name, network) = names.room(&self.meta, room).await;
                let sender_name = if m.is_edit { String::new() } else { names.sender(&self.meta, room, &m.sender).await };
                self.meta.learn_own(&m.sender).await;
                let doc = ChatDoc {
                    account: self.acct().to_string(),
                    room: room_id,
                    room_name,
                    network,
                    event_id: m.event_id,
                    own: self.meta.is_own(&m.sender),
                    sender: m.sender,
                    sender_name,
                    ts: m.ts,
                    msgtype: m.msgtype,
                    body: m.body,
                    filename: m.filename,
                    file_text: None,
                    content_ts: m.ts,
                    is_edit: m.is_edit,
                    edit_id: if m.is_edit { m.source.clone() } else { String::new() },
                    media: m.media.clone().unwrap_or_default(),
                    ..Default::default()
                };
                Some(Op::Upsert { doc: Box::new(doc), file: m.file, source: m.source, media: m.media })
            }
        }
    }

    /// Write changes to the index, then note undecrypted messages and files
    /// for Tika (a message indexed now is no longer undecrypted). Nothing is
    /// written once the account was forgotten.
    async fn write(&self, ops: Vec<Op>) -> Result<(), String> {
        if ops.is_empty() {
            return Ok(());
        }
        let tika = crate::search::extract::global().cloned();
        let _guard = history_lock(&self.user, self.acct()).await;
        let hidden = removed_or_empty(&self.user, &self.client).await;
        let events = ops.iter().flat_map(|op| match op {
            Op::Upsert { doc, source, .. } => [Some(doc.event_id.clone()), Some(source.clone())],
            Op::Delete { event_id, .. } | Op::Utd { event_id, .. } => [Some(event_id.clone()), None],
        }).flatten().collect();
        let histories = super::history::for_events(&self.user, &self.client, events).await?;
        let ops: Vec<_> = ops.into_iter().filter(|op| allowed_in_history(&histories, op) && match op {
            Op::Upsert { doc, .. } => !hidden.contains(&(doc.room.clone(), doc.event_id.clone())),
            Op::Delete { room, event_id, .. } | Op::Utd { room, event_id, .. } => !hidden.contains(&(room.clone(), event_id.clone())),
        }).collect();
        let keep = self.keeps(&ops).await;
        let already = self.already_kept(&ops).await;
        let mut upserts = Vec::new();
        let mut removals = Vec::new();
        let mut utds = Vec::new();
        let mut files = Vec::new();
        let mut resolved = Vec::new();
        let mut noted = Vec::new();
        let mut kept = Vec::new();
        let mut forgotten = Vec::new();
        for op in ops {
            match op {
                Op::Delete { room, event_id, by, by_other, disappeared, at } => {
                    // Kept before (seen deleted again, as history is read):
                    // stays as it is, in the index too.
                    if already.contains(&event_id) {
                        continue;
                    }
                    // Kept: someone else deleted a message of someone else's
                    // that is in the index (or earlier in this batch).
                    let doc = if keep && by_other { self.indexed(&upserts, &event_id).await } else { None };
                    match doc.filter(|d| !d.own) {
                        Some(d) => kept.push(kept_row(d, by, disappeared, if at > 0 { at / 1000 } else { now_secs() })),
                        None => {
                            forgotten.push(event_id.clone());
                            removals.push(Removal { account: self.acct().to_string(), room, event_id });
                        }
                    }
                }
                Op::Upsert { doc, file, source, media } => {
                    // An edit sent after removal can refer to an older original.
                    if doc.is_edit && histories.contains_key(&doc.room) && self.indexed(&upserts, &doc.event_id).await.is_none() {
                        continue;
                    }
                    if keep && !doc.own && !doc.is_edit
                        && let Some(m) = media
                    {
                        noted.push((doc.room.clone(), doc.event_id.clone(), doc.ts, m));
                    }
                    if let (Some(t), Some((mime, size))) = (&tika, &file) {
                        let ct = crate::search::tika::effective_type(mime, Some(&doc.filename));
                        if t.allows(&ct, *size) {
                            files.push((doc.room.clone(), doc.event_id.clone(), doc.ts));
                        }
                    }
                    resolved.push(source);
                    upserts.push(*doc);
                }
                Op::Utd { room, event_id, session_id } => utds.push((room, event_id, session_id)),
            }
        }
        let mut file_again = Vec::new();
        if !upserts.is_empty() || !removals.is_empty() {
            let (engine, user, current) = (self.engine.clone(), self.user.clone(), self.current());
            let applied = tokio::task::spawn_blocking(move || engine.open_chat_index(&user)?.apply_if(upserts, &removals, &current))
                .await
                .map_err(|e| e.to_string())??;
            match applied {
                Some(again) => file_again = again,
                None => return Ok(()),
            }
        }
        if utds.is_empty() && files.is_empty() && resolved.is_empty() && file_again.is_empty() && noted.is_empty() && kept.is_empty() && forgotten.is_empty() {
            return Ok(());
        }
        let account = self.acct();
        let now = now_secs();
        let current = self.current();
        let identity = self.client.user_id().map(ToString::to_string);
        let new_files = db::pool::with_user_db(&self.db, &self.user, move |c| {
            if !current() {
                return Ok(false);
            }
            for (room, ev, session) in &utds {
                chat_index::add_utd(c, account, room, ev, session, now)?;
            }
            for ev in &resolved {
                chat_index::utd_resolved(c, account, ev)?;
            }
            if let Some(identity) = identity {
                let indexed: Vec<_> = resolved.iter().chain(utds.iter().map(|(_, event, _)| event)).cloned().collect();
                super::history::mark_indexed(c, &identity, &indexed)?;
            }
            let mut added = false;
            for (room, ev, ts) in &files {
                added |= chat_index::add_file(c, account, room, ev, *ts)?;
            }
            for ev in &file_again {
                chat_index::file_again(c, account, ev)?;
                added = true;
            }
            for (room, ev, ts, media) in &noted {
                chat_kept::note_media(c, account, room, ev, *ts, media, now)?;
            }
            for k in &kept {
                chat_kept::keep(c, k)?;
            }
            for ev in &forgotten {
                chat_kept::forget(c, account, ev)?;
            }
            Ok(added)
        })
        .await?;
        if new_files {
            self.files_wake.notify_one();
        }
        Ok(())
    }

    /// Whether this batch needs the user's "keep messages others delete"
    /// setting, and its value then.
    async fn keeps(&self, ops: &[Op]) -> bool {
        let needed = ops.iter().any(|op| match op {
            Op::Delete { by_other, .. } => *by_other,
            Op::Upsert { media, doc, .. } => media.is_some() && !doc.own,
            Op::Utd { .. } => false,
        });
        if !needed {
            return false;
        }
        db::pool::with_user_db(&self.db, &self.user, chat_kept::enabled).await.unwrap_or_else(|e| {
            tracing::warn!(user = %short(&self.user), error = %e, "Chat index: keep setting unreadable");
            false
        })
    }

    /// The messages this batch deletes that are kept already.
    async fn already_kept(&self, ops: &[Op]) -> std::collections::HashSet<String> {
        let ids: Vec<String> = ops.iter().filter_map(|op| if let Op::Delete { event_id, .. } = op { Some(event_id.clone()) } else { None }).collect();
        if ids.is_empty() {
            return Default::default();
        }
        let account = self.acct();
        match db::pool::with_user_db(&self.db, &self.user, move |c| chat_kept::for_events(c, account, &ids)).await {
            Ok(m) => m.into_keys().collect(),
            Err(e) => {
                tracing::warn!(user = %short(&self.user), error = %e, "Chat index: kept messages unreadable");
                Default::default()
            }
        }
    }

    /// A message as indexed: from this batch's upserts (a message and its
    /// deletion can come together), else from the index.
    async fn indexed(&self, batch: &[ChatDoc], event_id: &str) -> Option<ChatDoc> {
        if let Some(d) = batch.iter().rev().find(|d| d.event_id == event_id) {
            return Some(d.clone());
        }
        let (engine, user, account, id) = (self.engine.clone(), self.user.clone(), self.acct(), event_id.to_string());
        tokio::task::spawn_blocking(move || engine.open_chat_index(&user).ok().and_then(|ix| ix.get(account, &id))).await.ok().flatten()
    }

    /// Read every joined room's history backwards, newest rooms first; then
    /// catch up rooms with activity sync did not deliver in full.
    async fn backfill(&self) {
        let account = self.acct();
        let mut failures: u32 = 0;
        // Per room: times its history was started over, empty pages in a row.
        let mut restarts: HashMap<String, u32> = HashMap::new();
        let mut empty: HashMap<String, u32> = HashMap::new();
        // Let the first sync settle.
        tokio::time::sleep(Duration::from_secs(10)).await;
        // Opened now, so that one made new (other fields) is read again
        // right away.
        let (engine, user) = (self.engine.clone(), self.user.clone());
        if let Ok(Err(e)) = tokio::task::spawn_blocking(move || engine.open_chat_index(&user).map(|_| ())).await {
            tracing::warn!(user = %short(&self.user), error = %e, "Chat index: could not open");
        }
        let Some(identity) = self.client.user_id().map(ToString::to_string) else { return };
        let mut swept: Option<tokio::time::Instant> = None;
        let mut positions = HashMap::new();
        loop {
            self.restart_if_new_index().await;
            if swept.is_none_or(|t| t.elapsed() >= ROOM_SWEEP) {
                swept = Some(tokio::time::Instant::now());
                self.drop_left_rooms().await;
                self.refresh_history_positions(&mut positions).await;
            }
            let mut rooms: Vec<(String, i64)> = Vec::new();
            for r in self.client.joined_rooms() {
                if super::boards::is_board(&r) || self.meta.bridge_room(&r).await.is_some() {
                    continue;
                }
                rooms.push((r.room_id().to_string(), r.latest_event_timestamp().map_or(0, |t| u64::from(t.0) as i64)));
            }
            let owner = identity.clone();
            let next = db::pool::with_user_db(&self.db, &self.user, move |c| {
                chat_index::add_rooms(c, account, &rooms)?;
                super::history::finish_backfill(c, &owner, account)?;
                if let Some((room, events)) = super::history::pending_index(c, &owner, account)? {
                    return Ok(Some(Work::Verified { room, events }));
                }
                Ok(match chat_index::next_room(c, account)? {
                    Some((room, token)) => Some(Work::History { room, token }),
                    None => chat_index::next_catch_up(c, account)?.map(|(room, last, synced)| Work::CatchUp { room, last, synced }),
                })
            })
            .await;
            let work = match next {
                Ok(Some(w)) => w,
                Ok(None) => {
                    tokio::time::sleep(ROOM_SWEEP).await;
                    continue;
                }
                Err(e) => {
                    tracing::warn!(user = %short(&self.user), error = %e, "Chat index: backfill state unreadable");
                    tokio::time::sleep(ROOM_SWEEP).await;
                    continue;
                }
            };
            let room_id = match &work {
                Work::History { room, .. } | Work::CatchUp { room, .. } | Work::Verified { room, .. } => room.clone(),
            };
            let room = <&RoomId>::try_from(room_id.as_str())
                .ok()
                .and_then(|id| self.client.get_room(id))
                .filter(|r| r.state() == RoomState::Joined);
            let Some(room) = room else {
                // Left meanwhile: nothing more to read.
                let rid = room_id.clone();
                let _ = db::pool::with_user_db(&self.db, &self.user, move |c| match work {
                    Work::Verified { .. } => chat_index::clear_room(c, account, &rid),
                    _ => chat_index::page_read(c, account, &rid, None, 0, true, now_secs()),
                })
                .await;
                continue;
            };
            let result = match work {
                Work::History { token, .. } => {
                    let first = token.is_none();
                    self.page(&room, token).await.map(|(next, count, _)| {
                        // A page of filtered-out events only: go on, but not forever.
                        let next = next.filter(|_| !too_many_empty(&mut empty, &room_id, count));
                        (Some((next, count, first)), 0)
                    })
                }
                Work::CatchUp { last, synced, .. } => self.catch_up(&room, synced).await.map(|_| (None, last)),
                Work::Verified { events, .. } => self.read_verified(&room, &identity, events).await.map(|_| (None, 0)),
            };
            match result {
                Ok((page, caught_up_to)) => {
                    failures = 0;
                    let rid = room_id.clone();
                    let _ = db::pool::with_user_db(&self.db, &self.user, move |c| match page {
                        Some((next, count, first)) => chat_index::page_read(c, account, &rid, next.as_deref(), count, first, now_secs()),
                        None if caught_up_to != 0 => chat_index::caught_up(c, account, &rid, caught_up_to),
                        None => Ok(()),
                    })
                    .await;
                    tokio::time::sleep(PAGE_PAUSE).await;
                }
                Err(PageError::BadToken) => {
                    let rid = room_id.clone();
                    match bad_token(&mut restarts, &room_id) {
                        Some(wait) => {
                            tracing::info!(user = %short(&self.user), retry_s = wait.as_secs(), "Chat index: history token no longer valid; reading the room from the newest again");
                            let _ = db::pool::with_user_db(&self.db, &self.user, move |c| chat_index::restart_room(c, account, &rid)).await;
                            tokio::time::sleep(wait).await;
                        }
                        None => {
                            tracing::info!(user = %short(&self.user), "Chat index: history token refused again and again; leaving the room's older history unread");
                            empty.remove(&room_id);
                            let _ = db::pool::with_user_db(&self.db, &self.user, move |c| {
                                chat_index::page_read(c, account, &rid, None, 0, false, now_secs())
                            })
                            .await;
                        }
                    }
                }
                Err(PageError::Failed(e)) => {
                    failures += 1;
                    let wait = (Duration::from_secs(30) * 2u32.saturating_pow(failures.min(5) - 1)).min(Duration::from_secs(900));
                    tracing::info!(user = %short(&self.user), error = %e, retry_s = wait.as_secs(), "Chat index: could not read history");
                    tokio::time::sleep(wait).await;
                }
            }
        }
    }

    async fn refresh_history_positions(&self, positions: &mut HashMap<String, (Option<String>, Option<u64>)>) {
        let Ok(histories) = super::history::cleared_rooms(&self.user, &self.client).await else { return };
        for room in self.client.joined_rooms() {
            let id = room.room_id().as_str();
            if !histories.contains(id) { continue }
            let marker = (room.last_prev_batch(), room.latest_event_timestamp().map(|ts| ts.0.into()));
            if positions.get(id) == Some(&marker) { continue }
            match super::history::refresh(&self.user, &room, self.acct(), None).await {
                Ok(true) => { positions.insert(id.to_owned(), marker); }
                Ok(false) => {}
                Err(error) => tracing::warn!(%error, "Chat index: could not refresh history position"),
            }
        }
    }

    async fn read_verified(&self, room: &Room, identity: &str, events: Vec<String>) -> Result<(), PageError> {
        let mut names = Names::default();
        let mut ops = Vec::new();
        for event in &events {
            let Ok(id) = <&matrix_sdk::ruma::EventId>::try_from(event.as_str()) else { continue };
            let raw = tokio::time::timeout(REQUEST_TIMEOUT, room.load_or_fetch_event(id, None)).await
                .map_err(|_| PageError::Failed("Timed out reading verified chat event".into()))?;
            let raw = match raw {
                Ok(raw) => raw,
                Err(error) if error.as_client_api_error().is_some_and(|error| matches!(error.status_code.as_u16(), 400 | 403 | 404 | 410)) => {
                    // Gone or not ours to read; logged so a misbehaving server
                    // does not hide events from search without a trace.
                    let status = error.as_client_api_error().map(|error| error.status_code.as_u16());
                    tracing::info!(user = %short(&self.user), ?status, "Chat index: skipped a verified event the homeserver would not return");
                    continue;
                }
                Err(error) => return Err(PageError::Failed(error.to_string())),
            };
            if let Ok(value) = raw.raw().deserialize_as()
                && let Some(op) = self.op(room, parse_event(&value), &mut names).await
            {
                ops.push(op);
            }
        }
        self.write(ops).await.map_err(PageError::Failed)?;
        let identity = identity.to_owned();
        db::pool::with_user_db(&self.db, &self.user, move |conn| super::history::mark_indexed(conn, &identity, &events))
            .await.map_err(PageError::Failed)
    }

    /// Read a room from its newest event back to `synced` (ms), at most
    /// [`CATCH_UP_PAGES`] pages: what sync did not deliver.
    async fn catch_up(&self, room: &Room, synced: i64) -> Result<(), PageError> {
        let mut token = None;
        for _ in 0..CATCH_UP_PAGES {
            let (next, _, oldest) = self.page(room, token).await?;
            match next {
                Some(next) if oldest.is_none_or(|t| t >= synced) => token = Some(next),
                _ => break,
            }
            tokio::time::sleep(PAGE_PAUSE).await;
        }
        Ok(())
    }

    /// Read and index one page of a room's history from `token` backwards:
    /// the next page's token (`None` at the start of history), how many
    /// events it held and the oldest one's time.
    async fn page(&self, room: &Room, token: Option<String>) -> Result<(Option<String>, i64, Option<i64>), PageError> {
        let _slot = SLOTS.acquire().await.map_err(|e| PageError::Failed(e.to_string()))?;
        let mut opts = MessagesOptions::backward();
        opts.from = token.clone();
        opts.limit = PAGE_SIZE.into();
        let page = match tokio::time::timeout(REQUEST_TIMEOUT, room.messages(opts)).await {
            Err(_) => return Err(PageError::Failed("timed out".into())),
            Ok(Err(e)) => {
                let bad = token.is_some()
                    && matches!(e.client_api_error_kind(), Some(ErrorKind::InvalidParam | ErrorKind::BadJson | ErrorKind::NotFound | ErrorKind::Unrecognized));
                return Err(if bad { PageError::BadToken } else { PageError::Failed(e.to_string()) });
            }
            Ok(Ok(p)) => p,
        };
        let count = page.chunk.len() as i64;
        let oldest = page.chunk.iter().filter_map(|e| e.timestamp_raw()).map(|t| u64::from(t.0) as i64).min();
        let mut names = Names::default();
        let mut ops = Vec::new();
        for ev in &page.chunk {
            let parsed = match serde_json::from_str::<Value>(ev.raw().json().get()) {
                Ok(v) => parse_event(&v),
                Err(_) => continue,
            };
            if let Some(op) = self.op(room, parsed, &mut names).await {
                ops.push(op);
            }
        }
        self.write(ops).await.map_err(PageError::Failed)?;
        // No more: no end token, or the same token again. An empty page with
        // a new token (everything on it filtered out) is not the end.
        let next = page.end.filter(|end| Some(end) != token.as_ref());
        Ok((next, count, oldest))
    }

    /// Undecrypted messages: when keys for their session arrive, and due
    /// ones on a timer.
    async fn retry_undecrypted(&self) {
        let account = self.acct();
        let mut keys = self.client.encryption().room_keys_received_stream().await.map(Box::pin);
        let mut sweep = tokio::time::interval(RETRY_SWEEP);
        sweep.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        loop {
            // Which messages to try: those of sessions whose keys arrived,
            // or (timer, missed key updates) those due.
            let wake = tokio::select! {
                got = async {
                    match keys.as_mut() {
                        Some(s) => s.next().await,
                        None => std::future::pending().await,
                    }
                } => match got {
                    Some(Ok(infos)) => Wake::Sessions(infos.into_iter().map(|i| i.session_id).collect()),
                    Some(Err(_)) => Wake::Due,
                    None => Wake::StreamEnded,
                },
                _ = sweep.tick() => Wake::Due,
            };
            let (rows, timed) = match wake {
                Wake::StreamEnded => {
                    keys = None;
                    continue;
                }
                Wake::Sessions(sessions) => {
                    (db::pool::with_user_db(&self.db, &self.user, move |c| chat_index::utd_for_sessions(c, account, &sessions)).await, false)
                }
                Wake::Due => {
                    // Noted file contents nobody deleted in time are dropped.
                    let _ = db::pool::with_user_db(&self.db, &self.user, |c| chat_kept::prune_pending(c, now_secs())).await;
                    (db::pool::with_user_db(&self.db, &self.user, move |c| chat_index::utd_due(c, account, now_secs(), 200)).await, true)
                }
            };
            let Ok(rows) = rows else { continue };
            if rows.is_empty() {
                continue;
            }
            let mut names = Names::default();
            let mut ops = Vec::new();
            // Rows read now (whatever they turned out to be), and those still
            // unreadable (`false`) or gone for good (`true`).
            let mut decrypted = Vec::new();
            let mut still = Vec::new();
            for (room_id, event_id) in rows {
                let (Ok(rid), Ok(eid)) = (<&RoomId>::try_from(room_id.as_str()), <&EventId>::try_from(event_id.as_str())) else {
                    still.push((event_id, true));
                    continue;
                };
                let Some(room) = self.client.get_room(rid) else {
                    still.push((event_id, false));
                    continue;
                };
                match tokio::time::timeout(REQUEST_TIMEOUT, room.event(eid, None)).await {
                    Ok(Ok(ev)) if !ev.kind.is_utd() => {
                        let parsed = serde_json::from_str::<Value>(ev.raw().json().get()).map(|v| parse_event(&v)).unwrap_or(Parsed::Skip);
                        // An edit, a redaction or nothing to index: the row is
                        // done all the same (by its own ID).
                        if let Some(op) = self.op(&room, parsed, &mut names).await {
                            ops.push(op);
                        }
                        decrypted.push(event_id);
                    }
                    _ => still.push((event_id, false)),
                }
            }
            let indexed = ops.len();
            if let Err(e) = self.write(ops).await {
                tracing::warn!(user = %short(&self.user), error = %e, "Chat index: could not write decrypted messages");
                still.extend(decrypted.drain(..).map(|ev| (ev, false)));
            }
            let now = now_secs();
            let current = self.current();
            let _ = db::pool::with_user_db(&self.db, &self.user, move |c| {
                if !current() {
                    return Ok(());
                }
                for ev in &decrypted {
                    chat_index::utd_resolved(c, account, ev)?;
                }
                for (ev, gone) in &still {
                    if *gone {
                        chat_index::utd_resolved(c, account, ev)?;
                    } else if timed {
                        chat_index::utd_failed(c, account, ev, now)?;
                    }
                }
                Ok(())
            })
            .await;
            if indexed > 0 {
                tracing::info!(user = %short(&self.user), indexed, "Chat index: messages decrypted later indexed");
            }
        }
    }

    /// Files to read, one at a time.
    async fn files(&self) {
        let account = self.acct();
        let mut heic_checked = false;
        loop {
            tokio::select! {
                _ = self.files_wake.notified() => {}
                _ = tokio::time::sleep(RETRY_SWEEP) => {}
            }
            let Some(tika) = crate::search::extract::global().cloned() else { continue };
            if !heic_checked {
                heic_checked = self.queue_old_heic(&tika).await;
            }
            loop {
                if tika.paused() {
                    break;
                }
                let due = db::pool::with_user_db(&self.db, &self.user, move |c| chat_index::files_due(c, account, now_secs(), 20)).await;
                let Ok(due) = due else { break };
                if due.is_empty() {
                    break;
                }
                let mut stop = false;
                for (room_id, event_id) in due {
                    let outcome = self.read_file(&tika, &room_id, &event_id).await;
                    let ev = event_id.clone();
                    let now = now_secs();
                    let _ = db::pool::with_user_db(&self.db, &self.user, move |c| match outcome {
                        FileOutcome::Done => chat_index::file_done(c, account, &ev),
                        FileOutcome::Retry => chat_index::file_failed(c, account, &ev, now),
                        FileOutcome::Later => Ok(()),
                    })
                    .await;
                    if outcome == FileOutcome::Later {
                        stop = true;
                        break;
                    }
                    tokio::time::sleep(Duration::from_millis(200)).await;
                }
                if stop {
                    break;
                }
            }
        }
    }

    /// Once per account, in a build that reads HEIC/HEIF pictures (#102):
    /// queue those indexed before it, which were left unread then. Done
    /// when `user_meta` has [`HEIC_QUEUED`] for the account. True when
    /// there is nothing more to do (done now or before, or not wanted).
    async fn queue_old_heic(&self, tika: &crate::search::extract::Extractor) -> bool {
        use rusqlite::OptionalExtension;
        if !crate::ocr::render::available() || !tika.allows("image/heic", 1 << 20) {
            return true;
        }
        let account = self.acct();
        let key = format!("{HEIC_QUEUED}{account}");
        let k = key.clone();
        let done = db::pool::with_user_db(&self.db, &self.user, move |c| {
            c.query_row("SELECT 1 FROM user_meta WHERE key = ?1", [&k], |_| Ok(())).optional().map(|r| r.is_some()).map_err(|e| e.to_string())
        })
        .await;
        match done {
            Ok(true) => return true,
            Ok(false) => {}
            Err(_) => return false,
        }
        let (engine, user) = (self.engine.clone(), self.user.clone());
        let found = tokio::task::spawn_blocking(move || engine.open_chat_index(&user)?.heic_files(account)).await;
        let Ok(Ok(found)) = found else { return false };
        let current = self.current();
        let queued = db::pool::with_user_db(&self.db, &self.user, move |c| {
            if !current() {
                return Ok(None);
            }
            let tx = db::write_tx(c).map_err(|e| e.to_string())?;
            let mut queued = 0usize;
            for (room, ev, ts) in &found {
                queued += usize::from(chat_index::add_file(&tx, account, room, ev, *ts)?);
            }
            tx.execute("INSERT OR REPLACE INTO user_meta (key, value) VALUES (?1, '1')", [&key]).map_err(|e| e.to_string())?;
            tx.commit().map_err(|e| e.to_string())?;
            Ok(Some(queued))
        })
        .await;
        match queued {
            Ok(Some(n)) => {
                if n > 0 {
                    tracing::info!(user = %short(&self.user), queued = n, "Chat index: HEIC/HEIF pictures queued for the OCR");
                    self.files_wake.notify_one();
                }
                true
            }
            Ok(None) => true,
            Err(e) => {
                tracing::debug!(error = %e, "Chat index: queuing HEIC pictures failed");
                false
            }
        }
    }

    /// Download (and decrypt) one file and index its text.
    async fn read_file(&self, tika: &crate::search::extract::Extractor, room_id: &str, event_id: &str) -> FileOutcome {
        use crate::search::extract::ExtractError;
        use crate::search::tika::effective_type;
        let (Ok(rid), Ok(eid)) = (<&RoomId>::try_from(room_id), <&EventId>::try_from(event_id)) else { return FileOutcome::Done };
        let Some(room) = self.client.get_room(rid) else { return FileOutcome::Done };
        let ev = match tokio::time::timeout(REQUEST_TIMEOUT, room.load_or_fetch_event(eid, None)).await {
            Ok(Ok(ev)) if !ev.kind.is_utd() => ev,
            Ok(Ok(_)) => return FileOutcome::Retry,
            Ok(Err(e)) if matches!(e.client_api_error_kind(), Some(ErrorKind::NotFound)) => return FileOutcome::Done,
            _ => return FileOutcome::Retry,
        };
        let Ok(v) = serde_json::from_str::<Value>(ev.raw().json().get()) else { return FileOutcome::Done };
        let Parsed::Message(m) = parse_event(&v) else { return FileOutcome::Done };
        let Some((mime, size)) = m.file else { return FileOutcome::Done };
        let ct = effective_type(&mime, Some(&m.filename));
        if !tika.allows(&ct, size) {
            return FileOutcome::Done;
        }
        let Some(source) = super::media::source(&v["content"]) else { return FileOutcome::Done };
        // `info.size` is the sender's word: ask the homeserver before
        // downloading a file larger than Tika takes.
        match tokio::time::timeout(DOWNLOAD_TIMEOUT, super::media::served_size(&self.client, &source, super::media::max_serve_bytes())).await {
            Ok(Ok(n)) if tika.allows(&ct, n) => {}
            Ok(Ok(_)) => return FileOutcome::Done,
            Ok(Err(e)) => {
                tracing::info!(user = %short(&self.user), error = %e, "Chat index: could not check a file's size");
                return FileOutcome::Retry;
            }
            Err(_) => return FileOutcome::Retry,
        }
        let req = MediaRequestParameters { source, format: MediaFormat::File };
        let data = match tokio::time::timeout(DOWNLOAD_TIMEOUT, self.client.media().get_media_content(&req, false)).await {
            Ok(Ok(d)) => d,
            Ok(Err(e)) => {
                tracing::info!(user = %short(&self.user), error = %e, "Chat index: could not download a file");
                return FileOutcome::Retry;
            }
            Err(_) => return FileOutcome::Retry,
        };
        if !tika.allows(&ct, data.len() as u64) {
            return FileOutcome::Done;
        }
        match tika.extract(&data, &ct, crate::search::attachments::MAX_TEXT_PER_MESSAGE).await {
            Ok(text) => {
                if text.trim().is_empty() {
                    return FileOutcome::Done;
                }
                let (engine, user, account, ev, current) = (self.engine.clone(), self.user.clone(), self.acct(), m.event_id.clone(), self.current());
                match tokio::task::spawn_blocking(move || engine.open_chat_index(&user)?.set_file_text_if(account, &ev, text, &current)).await {
                    Ok(Ok(_)) => FileOutcome::Done,
                    _ => FileOutcome::Retry,
                }
            }
            // Not the file's fault (Tika down, every reader slot taken):
            // nothing recorded, later.
            Err(ExtractError::Down(_) | ExtractError::Busy) => FileOutcome::Later,
            Err(ExtractError::Unreadable(_)) => FileOutcome::Done,
            Err(e) => {
                tracing::info!(user = %short(&self.user), error = %e, "Chat index: file text extraction failed; will retry");
                FileOutcome::Retry
            }
        }
    }
}

/// The history token of `room` was refused: how long to wait before reading
/// it from the newest again, or `None` after [`MAX_RESTARTS`] (leave the
/// rest of its history unread).
fn bad_token(restarts: &mut HashMap<String, u32>, room: &str) -> Option<Duration> {
    let n = restarts.entry(room.to_string()).or_default();
    *n += 1;
    if *n > MAX_RESTARTS {
        restarts.remove(room);
        return None;
    }
    Some((Duration::from_secs(30) * 2u32.pow(*n - 1)).min(Duration::from_secs(900)))
}

/// Count a page of `count` events of `room`: whether too many empty pages
/// came in a row ([`MAX_EMPTY_PAGES`]).
fn too_many_empty(empty: &mut HashMap<String, u32>, room: &str, count: i64) -> bool {
    if count > 0 {
        empty.remove(room);
        return false;
    }
    let n = empty.entry(room.to_string()).or_default();
    *n += 1;
    if *n >= MAX_EMPTY_PAGES {
        empty.remove(room);
        return true;
    }
    false
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum FileOutcome {
    Done,
    Retry,
    /// Tika is down: not the file's fault, nothing recorded.
    Later,
}

/// What the history job does next.
enum Work {
    History { room: String, token: Option<String> },
    CatchUp { room: String, last: i64, synced: i64 },
    Verified { room: String, events: Vec<String> },
}

enum Wake {
    Sessions(Vec<String>),
    Due,
    StreamEnded,
}

enum PageError {
    /// The stored token is not accepted: start the room again.
    BadToken,
    Failed(String),
}

/// Room and sender names looked up once per batch.
#[derive(Default)]
struct Names {
    rooms: HashMap<String, (String, String)>,
    senders: HashMap<(String, String), String>,
}

impl Names {
    async fn room(&mut self, meta: &RoomMeta, room: &Room) -> (String, String) {
        let id = room.room_id().to_string();
        if let Some(v) = self.rooms.get(&id) {
            return v.clone();
        }
        let v = (meta.room_name(room).await.unwrap_or_default(), meta.network(room).await.unwrap_or_default());
        self.rooms.insert(id, v.clone());
        v
    }

    async fn sender(&mut self, meta: &RoomMeta, room: &Room, sender: &str) -> String {
        let key = (room.room_id().to_string(), sender.to_string());
        if let Some(v) = self.senders.get(&key) {
            return v.clone();
        }
        let v = meta.sender_name(room, sender).await;
        self.senders.insert(key, v.clone());
        v
    }
}

/// The user disconnected an account: its messages leave the index and its
/// progress is forgotten; with no account left the index goes as a whole.
pub async fn forget(user: &str, account: Account, other_connected: bool) {
    // First: writes of the account's stopped indexer still running (a
    // blocking index write cannot be aborted) are dropped from here on.
    *GENERATIONS.lock().unwrap_or_else(|e| e.into_inner()).entry(format!("{user}|{}", account.as_str())).or_default() += 1;
    let (Some(engine), Some(db)) = (ENGINE.get().cloned(), DB.get().cloned()) else { return };
    let (u, a) = (user.to_string(), account.as_str());
    let removed = tokio::task::spawn_blocking(move || {
        if other_connected {
            if !engine.has_chat_index(&u) {
                return Ok(());
            }
            engine.open_chat_index(&u)?.delete_account(a)
        } else {
            engine.remove_chat_index(&u)
        }
    })
    .await;
    if !matches!(removed, Ok(Ok(()))) {
        tracing::warn!(user = %short(user), "Chat index: could not remove a disconnected account's messages");
    }
    if let Err(e) = db::pool::with_user_db(&db, user, move |c| {
        // Full Matrix sign-out discards the local account. Keep only the
        // cutoff needed if the same identity reconnects, never its titles.
        let tx = db::write_tx(c).map_err(|e| e.to_string())?;
        tx.execute("DELETE FROM chat_history WHERE account=? AND cutoff=0", [a]).map_err(|e| e.to_string())?;
        tx.execute("UPDATE chat_history SET name='',receiver='',latest=0,active=0 WHERE account=?", [a]).map_err(|e| e.to_string())?;
        tx.execute("UPDATE chat_history_events SET indexed=0 WHERE indexed=1 AND EXISTS (
            SELECT 1 FROM chat_history h WHERE h.identity=chat_history_events.identity
            AND h.room=chat_history_events.room AND h.account=?)", [a]).map_err(|e| e.to_string())?;
        chat_index::clear_account(&tx, a)?;
        tx.commit().map_err(|e| e.to_string())
    }).await {
        tracing::warn!(user = %short(user), error = %e, "Chat index: could not clear its state");
    }
}

// Serialize removal with both paths that can repopulate the index.
// Each user's account has its own lock, independent of other users.
static WRITES: LazyLock<std::sync::Mutex<HashMap<String, Arc<tokio::sync::Mutex<()>>>>> = LazyLock::new(Default::default);

pub async fn history_lock(user: &str, account: &str) -> tokio::sync::OwnedMutexGuard<()> {
    let lock = WRITES.lock().unwrap_or_else(|e| e.into_inner()).entry(format!("{user}|{account}")).or_default().clone();
    lock.lock_owned().await
}

pub fn history_db() -> Result<&'static db::pool::DbPoolManager, String> {
    DB.get().map(Arc::as_ref).ok_or_else(|| "Chat database unavailable".into())
}

pub fn remove_room_index(user: &str, account: &str, room: &str) -> Result<(), String> {
    // Without the search engine nothing was indexed.
    let Some(engine) = ENGINE.get() else { return Ok(()) };
    if engine.has_chat_index(user) {
        engine.open_chat_index(user)?.delete_room(account, room)?;
    }
    Ok(())
}

pub type Removed = std::collections::HashSet<(String, String)>;

pub async fn removed(user: &str, client: &Client) -> Result<Removed, String> {
    let db = DB.get().ok_or("Chat database unavailable")?;
    let identity = client.user_id().ok_or("Chat identity unavailable")?.to_string();
    db::pool::with_user_db(db, user, move |conn| {
        let mut stmt = conn.prepare("SELECT room,event FROM chat_removed WHERE identity=?").map_err(|e| e.to_string())?;
        stmt.query_map([identity], |row| Ok((row.get(0)?, row.get(1)?))).map_err(|e| e.to_string())?
            .collect::<Result<Removed, _>>().map_err(|e| e.to_string())
    }).await
}

/// [`removed`] for reading: a hide list that cannot be read counts as
/// empty (logged), so the room list, the timeline and indexing go on rather
/// than fail. Removing messages reads it strictly.
pub async fn removed_or_empty(user: &str, client: &Client) -> Removed {
    fail_open(user, removed(user, client).await)
}

fn fail_open(user: &str, hidden: Result<Removed, String>) -> Removed {
    hidden.unwrap_or_else(|e| {
        tracing::warn!(user = %short(user), error = %e, "Chat: removed messages unreadable, showing all");
        Removed::new()
    })
}

pub fn remove_indexed(user: &str, account: &str, room: &str, ids: &[String]) -> Result<(), String> {
    let engine = ENGINE.get().ok_or("Chat search unavailable")?;
    if engine.has_chat_index(user) {
        let ix = engine.open_chat_index(user)?;
        let removals: Vec<_> = ids.iter().filter(|id| ix.get(account, id).is_some_and(|doc| doc.room == room))
            .map(|id| Removal { account: account.into(), room: room.into(), event_id: id.clone() }).collect();
        ix.apply_if(Vec::new(), &removals, &|| true)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn history_drops_old_messages_keys_and_edits_to_old_targets() {
        let room = "!room:example.com";
        let histories = HashMap::from([(room.into(), super::super::history::Visibility {
            events: ["$late".into(), "$edit".into()].into_iter().collect(),
            latest: Some("$late".into()),
        })]);
        let message = |event: &str, source: &str, ts: i64| Op::Upsert {
            doc: Box::new(ChatDoc { room: room.into(), event_id: event.into(), ts, ..Default::default() }),
            file: None, source: source.into(), media: None,
        };
        assert!(!allowed_in_history(&histories, &message("$future", "$future", 9000)));
        assert!(allowed_in_history(&histories, &message("$late", "$late", 10)));
        assert!(allowed_in_history(&histories, &message("$late", "$edit", 40)));
        assert!(!allowed_in_history(&histories, &message("$future", "$edit", 40)));
        let utd = |event: &str| Op::Utd { room: room.into(), event_id: event.into(), session_id: "key".into() };
        assert!(!allowed_in_history(&histories, &utd("$future")));
        assert!(allowed_in_history(&histories, &utd("$late")));
    }

    #[test]
    fn events_become_index_changes() {
        let text = json!({"type": "m.room.message", "event_id": "$1", "sender": "@anna:example.com", "origin_server_ts": 5,
            "content": {"msgtype": "m.text", "body": "hello **there**", "format": "org.matrix.custom.html", "formatted_body": "hello <b>there</b>"}});
        let Parsed::Message(m) = parse_event(&text) else { panic!() };
        assert_eq!((m.event_id.as_str(), m.body.as_str(), m.ts, m.is_edit, m.file.is_none()), ("$1", "hello there", 5, false, true));

        let edit = json!({"type": "m.room.message", "event_id": "$2", "sender": "@anna:example.com", "origin_server_ts": 9,
            "content": {"msgtype": "m.text", "body": "* fixed", "m.new_content": {"msgtype": "m.text", "body": "fixed"},
                "m.relates_to": {"rel_type": "m.replace", "event_id": "$1"}}});
        let Parsed::Message(e) = parse_event(&edit) else { panic!() };
        assert_eq!((e.event_id.as_str(), e.source.as_str(), e.body.as_str(), e.is_edit), ("$1", "$2", "fixed", true));
        assert_eq!(m.source, "$1");

        let reply = json!({"type": "m.room.message", "event_id": "$3", "sender": "@bob:example.com", "origin_server_ts": 1,
            "content": {"msgtype": "m.text", "body": "> <@anna:example.com> hello\n\nyes indeed",
                "format": "org.matrix.custom.html",
                "formatted_body": "<mx-reply><blockquote>hello</blockquote></mx-reply>yes indeed",
                "m.relates_to": {"m.in_reply_to": {"event_id": "$1"}}}});
        let Parsed::Message(r) = parse_event(&reply) else { panic!() };
        assert_eq!(r.body, "yes indeed");
        let mut plain_reply = reply.clone();
        plain_reply["content"].as_object_mut().unwrap().remove("formatted_body");
        let Parsed::Message(r) = parse_event(&plain_reply) else { panic!() };
        assert_eq!(r.body, "yes indeed");

        let file = json!({"type": "m.room.message", "event_id": "$4", "sender": "@anna:example.com", "origin_server_ts": 2,
            "content": {"msgtype": "m.file", "body": "offer.pdf", "info": {"mimetype": "application/pdf", "size": 1234},
                "file": {"url": "mxc://example.com/f"}}});
        let Parsed::Message(f) = parse_event(&file) else { panic!() };
        assert_eq!((f.filename.as_str(), f.body.as_str()), ("offer.pdf", ""));
        assert_eq!(f.file, Some(("application/pdf".into(), 1234)));

        let redaction = json!({"type": "m.room.redaction", "event_id": "$5", "redacts": "$1", "content": {}});
        assert_eq!(parse_event(&redaction), Parsed::Delete(Deletion::unknown("$1")));
        let redaction_v11 = json!({"type": "m.room.redaction", "event_id": "$6", "content": {"redacts": "$4"}});
        assert_eq!(parse_event(&redaction_v11), Parsed::Delete(Deletion::unknown("$4")));
        let redacted = json!({"type": "m.room.message", "event_id": "$7", "content": {}, "unsigned": {"redacted_because": {}}});
        assert_eq!(parse_event(&redacted), Parsed::Delete(Deletion::unknown("$7")));

        assert_eq!(f.media.as_deref().map(|m| serde_json::from_str::<Value>(m).unwrap()),
            Some(json!({"msgtype": "m.file", "body": "offer.pdf", "info": {"mimetype": "application/pdf", "size": 1234},
                "file": {"url": "mxc://example.com/f"}})));
        assert_eq!(r.media, None, "text keeps no file content");

        let by_sender = json!({"type": "m.room.redaction", "event_id": "$11", "sender": "@whatsapp_1:example.com", "redacts": "$1", "content": {}});
        assert_eq!(parse_event(&by_sender), Parsed::Delete(Deletion { target: "$1".into(), by: "@whatsapp_1:example.com".into(), disappeared: false, at: 0 }));
        let timer = json!({"type": "m.room.redaction", "event_id": "$12", "sender": "@whatsappbot:example.com",
            "content": {"redacts": "$1", "reason": "Message disappeared"}});
        assert_eq!(parse_event(&timer), Parsed::Delete(Deletion { target: "$1".into(), by: "@whatsappbot:example.com".into(), disappeared: true, at: 0 }));
        let view_once = json!({"type": "m.room.redaction", "event_id": "$13", "sender": "@signalbot:example.com",
            "content": {"redacts": "$1", "com.beeper.view_limited": true}});
        assert!(matches!(parse_event(&view_once), Parsed::Delete(Deletion { disappeared: true, .. })));
        let seen_redacted = json!({"type": "m.room.message", "event_id": "$14", "content": {},
            "unsigned": {"redacted_because": {"type": "m.room.redaction", "sender": "@signal_2:example.com", "content": {"reason": "Message disappeared"}}}});
        assert_eq!(parse_event(&seen_redacted), Parsed::Delete(Deletion { target: "$14".into(), by: "@signal_2:example.com".into(), disappeared: true, at: 0 }));

        // A kept message goes back into a new index as it was kept.
        let k = chat_kept::Kept { account: "main".into(), event_id: "$k".into(), room_id: "!r:example.com".into(), sender: "@b:example.com".into(),
            ts: 7, msgtype: "m.text".into(), body: "kept".into(), kind: "deleted".into(), ..Default::default() };
        let d = kept_doc(k);
        assert_eq!((d.event_id.as_str(), d.body.as_str(), d.own, d.content_ts), ("$k", "kept", false, 7));
        let back = kept_row(d, "@b:example.com".into(), true, 9);
        assert_eq!((back.kind.as_str(), back.deleted_at, back.body.as_str()), ("disappeared", 9, "kept"));

        let utd = json!({"type": "m.room.encrypted", "event_id": "$8", "content": {"algorithm": "m.megolm.v1.aes-sha2", "session_id": "S", "ciphertext": "x"}});
        assert_eq!(parse_event(&utd), Parsed::Utd { event_id: "$8".into(), session_id: "S".into() });

        let state = json!({"type": "m.room.member", "event_id": "$9", "state_key": "@a:example.com", "content": {}});
        assert_eq!(parse_event(&state), Parsed::Skip);
        let verify = json!({"type": "m.room.message", "event_id": "$10", "content": {"msgtype": "m.key.verification.request", "body": "x"}});
        assert_eq!(parse_event(&verify), Parsed::Delete(Deletion::unknown("$10")));
    }

    #[test]
    fn a_refused_history_token_restarts_the_room_with_a_pause_a_few_times() {
        let mut restarts = HashMap::new();
        let waits: Vec<_> = (0..MAX_RESTARTS).map(|_| bad_token(&mut restarts, "!a:example.com")).collect();
        assert_eq!(waits, [Some(Duration::from_secs(30)), Some(Duration::from_secs(60)), Some(Duration::from_secs(120))]);
        // Another room counts on its own.
        assert_eq!(bad_token(&mut restarts, "!b:example.com"), Some(Duration::from_secs(30)));
        assert_eq!(bad_token(&mut restarts, "!a:example.com"), None, "then the room counts as read");
        assert!(!restarts.contains_key("!a:example.com"));
    }

    #[test]
    fn empty_pages_go_on_but_not_forever() {
        let mut empty = HashMap::new();
        for _ in 1..MAX_EMPTY_PAGES {
            assert!(!too_many_empty(&mut empty, "!a:example.com", 0));
        }
        // A page with events starts the count again.
        assert!(!too_many_empty(&mut empty, "!a:example.com", 3));
        for _ in 1..MAX_EMPTY_PAGES {
            assert!(!too_many_empty(&mut empty, "!a:example.com", 0));
        }
        assert!(too_many_empty(&mut empty, "!a:example.com", 0));
    }

    #[test]
    fn a_forgotten_account_drops_late_writes() {
        let before = generation("user-gen-test", "main");
        let current = {
            let g = before;
            move || generation("user-gen-test", "main") == g
        };
        assert!(current());
        *GENERATIONS.lock().unwrap().entry("user-gen-test|main".into()).or_default() += 1;
        assert!(!current());
        assert_eq!(generation("user-gen-test", "external"), 0);
    }

    #[test]
    fn unreadable_hide_list_reads_as_empty() {
        let hidden: Removed = [("!r:example.com".to_string(), "$e".to_string())].into();
        assert_eq!(fail_open("user", Ok(hidden.clone())), hidden);
        assert!(fail_open("user", Err("database locked".into())).is_empty());
    }
}
