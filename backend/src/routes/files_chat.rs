//! Files' *Chat files* place (#79): the files posted in the user's chats,
//! read-only, from the chat search index (`crate::search::chat`, which
//! keeps a file message's content), as *Mail attachments* lists mail's.
//!
//! - `GET /api/files/sources/chat-files?q=&type=&sender=&room=&chat=&network=
//!   &account=&after=&before=&group=chat&offset=&limit=` → `{available, items,
//!   groups, next_offset}` ([`ChatFilesResponse`]), newest first.
//!   `available` is false without chat for this user (the sidebar leaves
//!   the place out then).
//! - The file itself: `GET /api/chat/rooms/{room}/media/{event}` (inline for
//!   passive types, `?download=1` as an attachment; hardened as any
//!   untrusted file), `.../preview.pdf` for office files, and `POST
//!   /api/files/sources/chat-files/save` (*Save to Files*, with a link back
//!   to the message).
//!
//! Left out: stickers (their own event type, never indexed), voice
//! messages (recorded talk, not a file), edits, messages deleted or removed
//! by the user (#82: not in the index, and checked again here against the
//! rooms' history and the hide list, as chat search does), task boards and
//! bridge management rooms (never indexed).

use axum::extract::Query;
use axum::response::{IntoResponse, Response};
use axum::{Extension, Json};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::AppServices;
use crate::auth::session::SessionState;
use crate::error::AppError;
use crate::files::{kinds, query};
use crate::search::chat::{ChatDoc, FileScan};

/// File messages looked at per request at most (newest first).
const CHAT_SCAN: usize = 20_000;
/// Most files on one page.
const MAX_LIMIT: u32 = 500;

#[derive(Debug, Deserialize, Default, Clone)]
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts-export", ts(export))]
pub struct ChatFilesQuery {
    /// The Files search syntax (`crate::files::query`): words in the name,
    /// `type:`, `from:`, `in:` (chat name), sizes, dates.
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub q: Option<String>,
    /// `docs`, `sheets`, `slides`, `pdf`, `images`, `other`.
    #[serde(rename = "type")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub file_type: Option<String>,
    /// A Matrix ID, or part of the sender's name.
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub sender: Option<String>,
    /// One chat (its room ID).
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub room: Option<String>,
    /// Part of the chat's name.
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub chat: Option<String>,
    /// `whatsapp`, `signal`, ..., `matrix` (a plain Matrix room).
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub network: Option<String>,
    /// `main` or `external`.
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub account: Option<String>,
    /// Dates as in search (`2026-12-01`, `2026-12`, `last-week`).
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub after: Option<String>,
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub before: Option<String>,
    /// `chat`: grouped by chat (`groups`); else a flat list (`items`).
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub group: Option<String>,
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub offset: Option<u32>,
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub limit: Option<u32>,
}

/// A file posted in a chat.
#[derive(Debug, Clone, Serialize, PartialEq)]
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts-export", ts(export))]
pub struct ChatFileItem {
    /// `main` or `external`.
    pub account: String,
    pub room_id: String,
    pub room_name: String,
    /// `whatsapp`, `signal`, ..., or `matrix` for a plain Matrix room.
    pub network: String,
    pub event_id: String,
    /// The sender's Matrix ID.
    pub sender: String,
    pub sender_name: String,
    /// Sent by the user.
    pub own: bool,
    /// When it was sent, seconds.
    pub date: i64,
    pub filename: String,
    pub content_type: String,
    /// As the sender gave it (0: not known).
    pub size: u64,
    pub file_type: String,
    /// `m.file`, `m.image`, `m.video` or `m.audio`.
    pub msgtype: String,
    /// A small thumbnail can be had (`GET /api/chat/rooms/{room}/media/
    /// {event}?thumbnail=small`): see [`list_thumbnail`].
    pub thumbnail: bool,
}

/// One chat's files on this page, newest first.
#[derive(Debug, Clone, Serialize, PartialEq)]
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts-export", ts(export))]
pub struct ChatFileGroup {
    pub account: String,
    pub room_id: String,
    pub room_name: String,
    pub network: String,
    /// The newest file's date, seconds.
    pub date: i64,
    pub files: Vec<ChatFileItem>,
}

#[derive(Debug, Serialize)]
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts-export", ts(export))]
pub struct ChatFilesResponse {
    /// Chat is set up for this user (else the place is left out).
    pub available: bool,
    /// Flat list (without `group=chat`).
    pub items: Vec<ChatFileItem>,
    /// By chat (with `group=chat`), the chat with the newest file first. A
    /// chat can come again on the next page.
    pub groups: Vec<ChatFileGroup>,
    /// Pass as `offset` for the next page; `null` at the end.
    pub next_offset: Option<u32>,
}

/// A name for a file sent without one: what it is, with the extension of
/// its type (`image.jpg`).
fn fallback_name(msgtype: &str, mime: &str) -> String {
    let stem = match msgtype {
        "m.image" => "image",
        "m.video" => "video",
        "m.audio" => "audio",
        _ => "file",
    };
    let common = match mime {
        "image/jpeg" => Some("jpg"),
        "image/png" => Some("png"),
        "video/mp4" => Some("mp4"),
        "audio/mpeg" => Some("mp3"),
        "audio/ogg" => Some("ogg"),
        "application/pdf" => Some("pdf"),
        _ => None,
    };
    match common.or_else(|| mime_guess::get_mime_extensions_str(mime).and_then(|e| e.first().copied())) {
        Some(ext) => format!("{stem}.{ext}"),
        None => stem.to_string(),
    }
}

/// A HEIC/HEIF picture (by its type or name): browsers other than Safari
/// cannot show one.
pub(crate) fn is_heic(mime: &str, name: &str) -> bool {
    let m = mime.to_ascii_lowercase();
    let n = name.to_ascii_lowercase();
    m.starts_with("image/heic") || m.starts_with("image/heif") || n.ends_with(".heic") || n.ends_with(".heif")
}

/// Whether a file message has a small thumbnail for a list, one that never
/// needs the original: a picture's or video's thumbnail from the sender
/// (`info.thumbnail_url`, or `info.thumbnail_file` in an encrypted room), or
/// for a plain (unencrypted) picture the homeserver's. A HEIC picture only
/// with the sender's JPEG thumbnail or the homeserver's (served only when it
/// is a JPEG).
pub(crate) fn list_thumbnail(msgtype: &str, content: &Value, heic: bool) -> bool {
    let info = &content["info"];
    let sender = info["thumbnail_file"]["url"].as_str().is_some_and(|u| u.starts_with("mxc://"))
        || info["thumbnail_url"].as_str().is_some_and(|u| u.starts_with("mxc://"));
    let sender_ok = sender && (!heic || info["thumbnail_info"]["mimetype"].as_str() == Some("image/jpeg"));
    let plain = !content["file"].is_object() && content["url"].as_str().is_some_and(|u| u.starts_with("mxc://"));
    match msgtype {
        "m.image" => sender_ok || plain,
        "m.video" => sender,
        _ => false,
    }
}

/// The listed file of an indexed message, or `None` for one that is not a
/// file to list (a voice message, content without a file).
pub(crate) fn item_of(d: &ChatDoc) -> Option<ChatFileItem> {
    let media: Value = serde_json::from_str(&d.media).ok()?;
    if media.get("url").is_none() && media.get("file").is_none() {
        return None;
    }
    // Recorded voice (MSC3245): talk, not a file.
    if media.get("org.matrix.msc3245.voice").is_some() {
        return None;
    }
    let msgtype = media["msgtype"].as_str().filter(|t| crate::search::chat::FILE_MSGTYPES.contains(t)).unwrap_or(d.msgtype.as_str()).to_string();
    let info = &media["info"];
    let sent_type = info["mimetype"].as_str().unwrap_or_default();
    let name = Some(d.filename.trim())
        .filter(|n| !n.is_empty())
        .map(str::to_string)
        .unwrap_or_else(|| fallback_name(&msgtype, sent_type));
    let content_type = kinds::mime_for(&name, Some(sent_type).filter(|t| !t.is_empty()));
    let thumbnail = list_thumbnail(&msgtype, &media, is_heic(&content_type, &name));
    Some(ChatFileItem {
        account: d.account.clone(),
        room_id: d.room.clone(),
        room_name: d.room_name.clone(),
        network: if d.network.is_empty() { "matrix".to_string() } else { d.network.clone() },
        event_id: d.event_id.clone(),
        sender: d.sender.clone(),
        sender_name: d.sender_name.clone(),
        own: d.own,
        date: d.ts.div_euclid(1000),
        file_type: kinds::kind_of(&name, &content_type).to_string(),
        filename: name,
        content_type,
        size: info["size"].as_u64().unwrap_or(0),
        thumbnail,
        msgtype,
    })
}

/// What the request asks for, as a Files query and an index scan.
fn plan(q: &ChatFilesQuery) -> (query::FileQuery, FileScan, Option<String>) {
    let mut parsed = query::parse(q.q.as_deref().unwrap_or_default());
    if let Some(t) = q.file_type.as_deref().filter(|t| !t.is_empty() && *t != "all") {
        parsed.kinds.push(kinds::parse_kind(t).unwrap_or("none"));
    }
    if let Some(a) = q.after.as_deref().and_then(crate::routes::search::parse_date_start) {
        parsed.after = Some(parsed.after.map_or(a, |p| p.max(a)));
    }
    if let Some(b) = q.before.as_deref().and_then(crate::routes::search::parse_date_start) {
        parsed.before = Some(parsed.before.map_or(b, |p| p.min(b)));
    }
    let nonempty = |v: &Option<String>| v.as_deref().map(str::trim).filter(|s| !s.is_empty()).map(str::to_string);
    let network = nonempty(&q.network).map(|n| n.to_lowercase());
    // A plain Matrix room is indexed without a network.
    let scan = FileScan {
        account: nonempty(&q.account),
        room: nonempty(&q.room),
        network: network.clone().filter(|n| n != "matrix"),
        sender: nonempty(&q.sender),
        after: parsed.after.map(|s| s * 1000),
        before: parsed.before.map(|s| s * 1000),
        limit: CHAT_SCAN,
    };
    let only_plain = (network.as_deref() == Some("matrix")).then(|| "matrix".to_string());
    (parsed, scan, only_plain)
}

/// One page of the files among `docs` (newest first) that match, and
/// whether there are more; stops reading once the page is full.
pub(crate) fn page(docs: impl IntoIterator<Item = ChatDoc>, q: &ChatFilesQuery) -> (Vec<ChatFileItem>, bool) {
    let (parsed, _, only_plain) = plan(q);
    let chat = q.chat.as_deref().map(|c| c.trim().to_lowercase()).filter(|c| !c.is_empty());
    let (offset, limit) = (q.offset.unwrap_or(0) as usize, q.limit.unwrap_or(100).clamp(1, MAX_LIMIT) as usize);
    let mut out = Vec::new();
    let mut skipped = 0usize;
    for d in docs {
        if only_plain.is_some() && !d.network.is_empty() && d.network != "matrix" {
            continue;
        }
        let Some(item) = item_of(&d) else { continue };
        let room = item.room_name.to_lowercase();
        if chat.as_ref().is_some_and(|c| !room.contains(c.as_str())) {
            continue;
        }
        let from = format!("{} <{}>", item.sender_name, item.sender);
        let hit = parsed.matches(&query::Candidate {
            name: &item.filename,
            mime: &item.content_type,
            size: item.size,
            time: item.date,
            folder: false,
            path: &room,
            tags: &[],
            from: Some(&from),
        });
        if !hit {
            continue;
        }
        if skipped < offset {
            skipped += 1;
            continue;
        }
        if out.len() == limit {
            return (out, true);
        }
        out.push(item);
    }
    (out, false)
}

/// Items by chat, the chat with the newest file first.
pub(crate) fn grouped(items: Vec<ChatFileItem>) -> Vec<ChatFileGroup> {
    let mut groups: Vec<ChatFileGroup> = Vec::new();
    for item in items {
        match groups.iter_mut().find(|g| g.account == item.account && g.room_id == item.room_id) {
            Some(g) => g.files.push(item),
            None => groups.push(ChatFileGroup {
                account: item.account.clone(),
                room_id: item.room_id.clone(),
                room_name: item.room_name.clone(),
                network: item.network.clone(),
                date: item.date,
                files: vec![item],
            }),
        }
    }
    groups
}

/// An account (`main`, `external`) and what it hides: the rooms' history
/// visibility and the removed (room, event) pairs; `None` when unreadable.
#[cfg(feature = "matrix")]
pub(crate) type AccountCheck = (String, Option<(std::collections::HashMap<String, crate::matrix::history::Visibility>, crate::matrix::index::Removed)>);

/// Items the user may still see: not removed by them (the hide list), not
/// from before a removal of their chat's history (#82). Per account:
/// `(account, histories by room, hidden (room, event))`; an account whose
/// state could not be read (`None`), or that has no running client to read
/// it with (chat off on the server, not started, no room for more
/// clients), shows nothing.
#[cfg(feature = "matrix")]
pub(crate) fn visible_items(
    items: Vec<ChatFileItem>,
    checks: &[AccountCheck],
) -> Vec<ChatFileItem> {
    items
        .into_iter()
        .filter(|i| match checks.iter().find(|(a, _)| *a == i.account) {
            // No client for that account: what the user removed is not known.
            None => false,
            Some((_, None)) => false,
            Some((_, Some((histories, hidden)))) => {
                crate::matrix::history::visible(histories.get(&i.room_id), Some(&i.event_id)) && !hidden.contains(&(i.room_id.clone(), i.event_id.clone()))
            }
        })
        .collect()
}

/// Whether chat is set up for the user: an account connected, or its
/// index on disk.
#[cfg(feature = "matrix")]
async fn chat_available(services: &AppServices, user: &str) -> bool {
    if let Some(m) = crate::matrix::global()
        && !m.all(user).await.is_empty()
    {
        return true;
    }
    services.search_engine.has_chat_index(user)
}

/// Without chat (feature `matrix`) there are no chat files.
#[cfg(not(feature = "matrix"))]
async fn chat_available(_services: &AppServices, _user: &str) -> bool {
    false
}

/// The visibility state of each of the user's connected accounts.
#[cfg(feature = "matrix")]
async fn visibility_checks(user: &str, items: &[ChatFileItem]) -> Vec<AccountCheck> {
    #[cfg(test)]
    if let Some(accounts) = tests::RUNNING.lock().unwrap().get(user) {
        return accounts.iter().map(|a| (a.clone(), Some((Default::default(), Default::default())))).collect();
    }
    let mut out = Vec::new();
    let Some(m) = crate::matrix::global() else { return out };
    for c in m.all(user).await {
        let account = c.account.as_str();
        let events: Vec<String> = items.iter().filter(|i| i.account == account).map(|i| i.event_id.clone()).collect();
        if events.is_empty() {
            continue;
        }
        let histories = crate::matrix::history::for_events(user, &c.client, events).await;
        let hidden = crate::matrix::index::removed(user, &c.client).await;
        let state = match (histories, hidden) {
            (Ok(h), Ok(r)) => Some((h, r)),
            (Err(e), _) | (_, Err(e)) => {
                tracing::warn!(error = %e, "Chat files: could not verify what is visible");
                None
            }
        };
        out.push((account.to_string(), state));
    }
    out
}

/// `GET /api/files/sources/chat-files`: the files posted in the user's
/// chats, newest first (see the module).
pub async fn list(Extension(session): Extension<SessionState>, services: AppServices, Query(q): Query<ChatFilesQuery>) -> Result<Response, AppError> {
    let user = session.user_hash.clone();
    let available = chat_available(&services, &user).await;
    if !available || !services.search_engine.has_chat_index(&user) {
        return Ok(Json(ChatFilesResponse { available, items: Vec::new(), groups: Vec::new(), next_offset: None }).into_response());
    }
    if q.account.as_deref().is_some_and(|a| !a.is_empty() && a != "main" && a != "external") {
        return Err(AppError::BadRequest("unknown account".to_string()));
    }
    let (_, scan, _) = plan(&q);
    let engine = services.search_engine.clone();
    let (u, query) = (user.clone(), q.clone());
    let (items, more) = tokio::task::spawn_blocking(move || -> Result<_, String> {
        let ix = engine.open_chat_index(&u)?;
        Ok(page(ix.files(&scan)?, &query))
    })
    .await
    .map_err(|e| AppError::InternalError(e.to_string()))?
    .map_err(AppError::InternalError)?;
    let next_offset = more.then(|| q.offset.unwrap_or(0) + items.len() as u32);
    #[cfg(feature = "matrix")]
    let items = {
        let checks = visibility_checks(&user, &items).await;
        visible_items(items, &checks)
    };
    if q.group.as_deref() == Some("chat") {
        return Ok(Json(ChatFilesResponse { available, items: Vec::new(), groups: grouped(items), next_offset }).into_response());
    }
    Ok(Json(ChatFilesResponse { available, items, groups: Vec::new(), next_offset }).into_response())
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use serde_json::json;
    #[cfg(feature = "matrix")]
    use std::collections::{HashMap, HashSet};

    /// Tests: per user, the accounts whose chat clients run as it were, with
    /// nothing removed.
    #[cfg(feature = "matrix")]
    pub(crate) static RUNNING: std::sync::LazyLock<std::sync::Mutex<HashMap<String, Vec<String>>>> = std::sync::LazyLock::new(Default::default);

    fn doc(event: &str, ts: i64, room: &str, media: Value) -> ChatDoc {
        let filename = media["filename"].as_str().or(media["body"].as_str()).unwrap_or_default().to_string();
        ChatDoc {
            account: "main".into(),
            room: room.into(),
            room_name: if room == "!a:example.com" { "Alice".into() } else { "Book club".into() },
            network: if room == "!a:example.com" { "whatsapp".into() } else { String::new() },
            event_id: event.into(),
            sender: "@alice:example.com".into(),
            sender_name: "Alice Example".into(),
            ts,
            msgtype: media["msgtype"].as_str().unwrap_or("m.file").into(),
            filename,
            content_ts: ts,
            media: media.to_string(),
            ..Default::default()
        }
    }

    fn file(name: &str, mime: &str, size: u64) -> Value {
        json!({"msgtype": "m.file", "body": name, "url": "mxc://example.com/x", "info": {"mimetype": mime, "size": size}})
    }

    fn names(items: &[ChatFileItem]) -> Vec<&str> {
        items.iter().map(|i| i.filename.as_str()).collect()
    }

    fn docs() -> Vec<ChatDoc> {
        vec![
            doc("$5", 5_000_000, "!a:example.com", file("budget.xlsx", "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet", 5000)),
            doc("$4", 4_000_000, "!b:example.com", json!({"msgtype": "m.image", "body": "", "file": {"url": "mxc://example.com/i"}, "info": {"mimetype": "image/jpeg", "size": 300}})),
            doc("$3", 3_000_000, "!a:example.com", json!({"msgtype": "m.audio", "body": "Voice message.ogg", "url": "mxc://example.com/v",
                "info": {"mimetype": "audio/ogg"}, "org.matrix.msc3245.voice": {}})),
            doc("$2", 2_000_000, "!b:example.com", file("minutes.pdf", "application/pdf", 90_000)),
            doc("$1", 1_000_000, "!a:example.com", json!({"msgtype": "m.file", "body": "gone.txt"})),
        ]
    }

    #[test]
    fn files_are_listed_newest_first_without_voice_messages() {
        let (items, more) = page(docs(), &ChatFilesQuery::default());
        assert!(!more);
        assert_eq!(names(&items), ["budget.xlsx", "image.jpg", "minutes.pdf"], "no voice message, no content without a file");
        assert_eq!((items[0].file_type.as_str(), items[0].size, items[0].date), ("sheets", 5000, 5000));
        assert_eq!((items[1].file_type.as_str(), items[1].content_type.as_str()), ("images", "image/jpeg"));
        assert_eq!((items[0].network.as_str(), items[2].network.as_str()), ("whatsapp", "matrix"));
    }

    #[test]
    fn filters_and_paging() {
        let all = docs();
        let q = |f: &dyn Fn(&mut ChatFilesQuery)| {
            let mut q = ChatFilesQuery::default();
            f(&mut q);
            names(&page(all.clone(), &q).0).into_iter().map(str::to_string).collect::<Vec<_>>()
        };
        assert_eq!(q(&|q| q.file_type = Some("pdf".into())), ["minutes.pdf"]);
        assert_eq!(q(&|q| q.q = Some("budget".into())), ["budget.xlsx"]);
        assert_eq!(q(&|q| q.q = Some("larger:10k".into())), ["minutes.pdf"]);
        assert_eq!(q(&|q| q.q = Some("in:\"Book club\"".into())), ["image.jpg", "minutes.pdf"]);
        assert_eq!(q(&|q| q.chat = Some("ALICE".into())), ["budget.xlsx"]);
        assert_eq!(q(&|q| q.q = Some("from:alice".into())).len(), 3);
        assert_eq!(q(&|q| q.q = Some("from:bob".into())), Vec::<String>::new());
        assert_eq!(q(&|q| q.network = Some("matrix".into())), ["image.jpg", "minutes.pdf"]);
        assert_eq!(q(&|q| q.file_type = Some("nonsense".into())), Vec::<String>::new());

        let (first, more) = page(all.clone(), &ChatFilesQuery { limit: Some(2), ..Default::default() });
        assert_eq!((names(&first), more), (vec!["budget.xlsx", "image.jpg"], true));
        let (rest, more) = page(all.clone(), &ChatFilesQuery { limit: Some(2), offset: Some(2), ..Default::default() });
        assert_eq!((names(&rest), more), (vec!["minutes.pdf"], false));
    }

    #[test]
    fn only_pictures_and_videos_with_a_cheap_thumbnail_get_one() {
        let thumb = |msgtype: &str, name: &str, content: Value| {
            let mut c = content;
            c["msgtype"] = json!(msgtype);
            c["body"] = json!(name);
            item_of(&doc("$1", 1_000, "!a:example.com", c)).unwrap().thumbnail
        };
        let plain = json!({"url": "mxc://example.com/p", "info": {"mimetype": "image/jpeg"}});
        let enc = json!({"file": {"url": "mxc://example.com/e"}, "info": {"mimetype": "image/jpeg"}});
        let enc_thumb = json!({"file": {"url": "mxc://example.com/e"}, "info": {"mimetype": "image/jpeg",
            "thumbnail_file": {"url": "mxc://example.com/t"}, "thumbnail_info": {"mimetype": "image/jpeg"}}});
        // A plain picture: the homeserver's thumbnail; an encrypted one only its sender's.
        assert!(thumb("m.image", "a.jpg", plain.clone()));
        assert!(!thumb("m.image", "a.jpg", enc), "never the decrypted original");
        assert!(thumb("m.image", "a.jpg", enc_thumb.clone()));
        // A video only with the sender's thumbnail.
        assert!(!thumb("m.video", "v.mp4", json!({"url": "mxc://example.com/v", "info": {"mimetype": "video/mp4"}})));
        assert!(thumb("m.video", "v.mp4", json!({"url": "mxc://example.com/v", "info": {"mimetype": "video/mp4", "thumbnail_url": "mxc://example.com/t"}})));
        assert!(thumb("m.video", "v.mp4", enc_thumb));
        // Other files: none, even with a thumbnail.
        assert!(!thumb("m.file", "a.pdf", json!({"url": "mxc://example.com/f", "info": {"mimetype": "application/pdf", "thumbnail_url": "mxc://example.com/t"}})));
        assert!(!thumb("m.audio", "a.mp3", plain.clone()));
        // HEIC: the sender's thumbnail only when it is a JPEG (the homeserver's is served only as one).
        let heic = |ti: &str| json!({"file": {"url": "mxc://example.com/h"}, "info": {"mimetype": "image/heic",
            "thumbnail_file": {"url": "mxc://example.com/t"}, "thumbnail_info": {"mimetype": ti}}});
        assert!(thumb("m.image", "IMG_1.HEIC", heic("image/jpeg")));
        assert!(!thumb("m.image", "IMG_1.HEIC", heic("image/heic")));
        assert!(is_heic("application/octet-stream", "IMG_1.HEIC") && is_heic("image/heif", "x") && !is_heic("image/jpeg", "a.jpg"));
    }

    #[test]
    fn groups_are_by_chat() {
        let (items, _) = page(docs(), &ChatFilesQuery::default());
        let groups = grouped(items);
        assert_eq!(groups.len(), 2);
        assert_eq!((groups[0].room_name.as_str(), groups[0].files.len(), groups[0].date), ("Alice", 1, 5000));
        assert_eq!(names(&groups[1].files), ["image.jpg", "minutes.pdf"]);
    }

    #[cfg(feature = "matrix")]
    #[test]
    fn removed_messages_and_history_stay_hidden() {
        let (items, _) = page(docs(), &ChatFilesQuery::default());
        // Book club's history was removed up to after $2; $5 was removed by hand.
        let histories = HashMap::from([(
            "!b:example.com".to_string(),
            crate::matrix::history::Visibility { events: HashSet::from(["$4".to_string()]), latest: None },
        )]);
        let hidden = HashSet::from([("!a:example.com".to_string(), "$5".to_string())]);
        let checks = vec![("main".to_string(), Some((histories, hidden)))];
        assert_eq!(names(&visible_items(items.clone(), &checks)), ["image.jpg"]);
        // State that could not be read: nothing of that account.
        assert!(visible_items(items.clone(), &[("main".to_string(), None)]).is_empty());
        // No client for the account (chat off, not started): nothing of it.
        assert!(visible_items(items.clone(), &[("external".to_string(), None)]).is_empty());
        assert!(visible_items(items.clone(), &[]).is_empty());
        // Another account's state does not hide these.
        let all = (HashMap::new(), HashSet::new());
        assert_eq!(visible_items(items, &[("external".to_string(), None), ("main".to_string(), Some(all))]).len(), 3);
    }
}
