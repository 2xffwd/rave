//! Chat search (feature `matrix`): `/api/chat/search*`. See
//! [`crate::search::chat`] (the index) and [`crate::matrix::index`] (what
//! fills it).
//!
//! - `GET /chat/search?q=&account=main|external&room=&network=&sender=&after=
//!   <ms>&before=<ms>&offset=&limit=&order=recent|relevance` → `{hits,
//!   total, offset, limit, mail_only}`; `hits` as
//!   [`crate::search::chat::ChatHit`] (`snippet`, `file_snippet` plain
//!   text with `*_highlights` `[start, end)` in UTF-16 code units;
//!   `sender_highlights` over `sender_name`). `q` takes the mail search
//!   syntax plus `from:`, `after:`/`before:` (YYYY-MM-DD), `filename:` and
//!   `has:` (`file`, `image`, `video`, `audio`, `media`, `attachment`; `-has:`
//!   leaves them out); with a mail-only operator (`in:`, `is:`, `has:invite`,
//!   ...) the answer is empty and
//!   `mail_only` true. Newest first unless `order=relevance`; `limit` at
//!   most 100 (default 20). Every room the index holds is searched, muted
//!   and low-priority ones too.
//! - `GET /chat/search/status` → `{rooms_total, rooms_done, percent,
//!   messages, pending_decrypt, pending_files, history_scans, done}`: how
//!   far history has been read into the index; `history_scans` counts removed
//!   conversations still scanning for where their removal ends (their new
//!   messages show when that is done).

use axum::extract::Query;
use axum::response::{IntoResponse, Response};
use axum::{Extension, Json};
use serde::Deserialize;
use serde_json::json;

use crate::auth::session::SessionState;
use crate::db;
use crate::error::AppError;
use crate::search::chat::{parse_query, ChatQuery, MAX_LIMIT};
use crate::search::engine::SearchEngine;

/// Default page size.
const DEFAULT_LIMIT: usize = 20;
/// Longest query accepted.
const MAX_QUERY: usize = 1000;

#[derive(Deserialize, Default)]
pub struct SearchParams {
    #[serde(default)]
    pub q: String,
    pub account: Option<String>,
    pub room: Option<String>,
    pub network: Option<String>,
    pub sender: Option<String>,
    pub after: Option<i64>,
    pub before: Option<i64>,
    #[serde(default)]
    pub offset: usize,
    pub limit: Option<usize>,
    pub order: Option<String>,
}

fn nonempty(v: Option<String>) -> Option<String> {
    v.map(|s| s.trim().to_string()).filter(|s| !s.is_empty())
}

/// `GET /api/chat/search`.
pub async fn search(
    Extension(session): Extension<SessionState>,
    Extension(engine): Extension<std::sync::Arc<SearchEngine>>,
    Query(p): Query<SearchParams>,
) -> Result<Response, AppError> {
    if p.q.len() > MAX_QUERY {
        return Err(AppError::BadRequest("The search is too long".to_string()));
    }
    let account = nonempty(p.account);
    if account.as_deref().is_some_and(|a| a != "main" && a != "external") {
        return Err(AppError::BadRequest("unknown account".to_string()));
    }
    let limit = p.limit.unwrap_or(DEFAULT_LIMIT).clamp(1, MAX_LIMIT);
    let offset = p.offset.min(10_000);
    let mail_only = parse_query(&p.q).mail_only;
    let query = ChatQuery {
        text: p.q,
        account,
        room: nonempty(p.room),
        network: nonempty(p.network),
        sender: nonempty(p.sender),
        after: p.after,
        before: p.before,
        offset,
        limit,
        relevance: p.order.as_deref() == Some("relevance"),
    };
    let user = session.user_hash.clone();
    let (mut hits, mut total) = if mail_only || !engine.has_chat_index(&user) {
        (Vec::new(), 0)
    } else {
        crate::matrix::timing::phase("index", tokio::task::spawn_blocking(move || engine.open_chat_index(&user)?.search(&query)))
            .await
            .map_err(|e| AppError::InternalError(e.to_string()))?
            .map_err(AppError::InternalError)?
    };
    if !hits.is_empty() && let Some(manager) = crate::matrix::global() {
        // Recheck hits from an index opened before a removal or built by a
        // previous version of the history filter.
        let before = hits.len();
        for client in manager.all(&session.user_hash).await {
            let account = client.account.as_str();
            let events: Vec<_> = hits.iter().filter(|hit| hit.account == account)
                .map(|hit| hit.event_id.clone()).collect();
            if events.is_empty() { continue }
            match crate::matrix::timing::phase("history", crate::matrix::history::for_events(&session.user_hash, &client.client, events)).await {
                Ok(histories) => hits.retain(|hit| hit.account != account
                    || crate::matrix::history::visible(histories.get(&hit.room), Some(&hit.event_id))),
                Err(error) => {
                    tracing::warn!(%error, "Chat: could not verify search visibility");
                    hits.retain(|hit| hit.account != account);
                }
            }
        }
        total = total.saturating_sub(before - hits.len());
    }
    let mut hits = linked_names(&session.user_hash, hits).await;
    mark_kept(&session.user_hash, &mut hits).await;
    Ok(Json(json!({ "hits": hits, "total": total, "offset": offset, "limit": limit, "mail_only": mail_only })).into_response())
}

/// Hits from people linked to a contact (and chats with one) get the
/// contact's name: the index keeps the names messages had when indexed.
async fn linked_names(user: &str, mut hits: Vec<crate::search::chat::ChatHit>) -> Vec<crate::search::chat::ChatHit> {
    let Some(m) = crate::matrix::global() else { return hits };
    let clients = m.all(user).await;
    for hit in &mut hits {
        let Some(c) = clients.iter().find(|c| c.account.as_str() == hit.account) else { continue };
        if !hit.own
            && let Some(n) = c.meta.linked_name(&hit.sender).await
            && n != hit.sender_name
        {
            hit.sender_name = n;
            hit.sender_highlights.clear();
        }
        if let Ok(id) = matrix_sdk::ruma::RoomId::parse(&hit.room)
            && let Some(room) = c.client.get_room(&id)
            && let Some(n) = c.meta.linked_room_name(&room).await
        {
            hit.room_name = n;
        }
    }
    hits
}

/// `GET /api/chat/search/status`.
pub async fn status(
    Extension(session): Extension<SessionState>,
    Extension(engine): Extension<std::sync::Arc<SearchEngine>>,
    Extension(db_pool_manager): Extension<std::sync::Arc<db::pool::DbPoolManager>>,
) -> Result<Response, AppError> {
    let user = session.user_hash.clone();
    let clients = match crate::matrix::global() {
        Some(m) => m.all(&user).await,
        None => Vec::new(),
    };
    let accounts: Vec<&'static str> = clients.iter().map(|c| c.account.as_str()).collect();
    // The rooms the index reads: not task boards, not bridge management rooms.
    let mut joined: i64 = 0;
    for c in &clients {
        for r in c.client.joined_rooms() {
            if !crate::matrix::boards::is_board(&r) && c.meta.bridge_room(&r).await.is_none() {
                joined += 1;
            }
        }
    }
    let progress = db::pool::with_user_db(&db_pool_manager, &user, move |c| db::chat_index::progress(c, &accounts))
        .await
        .map_err(AppError::InternalError)?;
    let messages = if engine.has_chat_index(&user) {
        let u = user.clone();
        tokio::task::spawn_blocking(move || engine.open_chat_index(&u).map(|ix| ix.num_docs()).unwrap_or(0)).await.unwrap_or(0)
    } else {
        0
    };
    let (percent, done) = percent_done(progress.rooms_total, progress.rooms_done, joined);
    Ok(Json(json!({
        "rooms_total": progress.rooms_total.max(joined),
        "rooms_done": progress.rooms_done,
        "percent": percent,
        "messages": messages,
        "pending_decrypt": progress.pending_decrypt,
        "pending_files": progress.pending_files,
        "history_scans": progress.history_scans,
        "done": done,
    }))
    .into_response())
}

/// History read, in percent of the rooms, and whether all of it is. Joined
/// rooms the backfill has not noted yet count as not done.
fn percent_done(noted: i64, done: i64, joined: i64) -> (i64, bool) {
    let total = noted.max(joined);
    if total == 0 {
        return (100, true);
    }
    let done = done.min(total);
    (done * 100 / total, done == total)
}

/// Hits that are messages others deleted, kept by the user: marked.
async fn mark_kept(user: &str, hits: &mut [crate::search::chat::ChatHit]) {
    for account in [crate::matrix::Account::Main, crate::matrix::Account::External] {
        let ids: Vec<String> = hits.iter().filter(|h| h.account == account.as_str()).map(|h| h.event_id.clone()).collect();
        if ids.is_empty() {
            continue;
        }
        let kept = crate::matrix::index::kept_for(user, account, ids).await;
        for h in hits.iter_mut().filter(|h| h.account == account.as_str()) {
            if let Some(k) = kept.get(&h.event_id) {
                h.deleted = Some(k.kind.clone());
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn progress_counts_rooms_not_noted_yet() {
        assert_eq!(percent_done(0, 0, 0), (100, true));
        assert_eq!(percent_done(0, 0, 4), (0, false));
        assert_eq!(percent_done(5, 2, 4), (40, false));
        assert_eq!(percent_done(5, 5, 5), (100, true));
    }
}

