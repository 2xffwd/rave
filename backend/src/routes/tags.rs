use std::sync::Arc;

use axum::extract::{Path, Query};
use axum::response::{IntoResponse, Response};
use axum::{Extension, Json};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::auth::session::SessionState;
use crate::db;
use crate::db::tags::{MessageTag, Tag};
use crate::config::AppConfig;
use crate::error::AppError;
use crate::filter_suggest::Kind;
use crate::routes::filter_suggestions;
use crate::imap::client::{ImapClient, ImapCredentials};
use crate::folder_cipher::FolderId;
use crate::routes::messages::types::{default_per_page, MessageSummary};

// ---------------------------------------------------------------------------
// Request / response types
// ---------------------------------------------------------------------------

#[derive(Deserialize)]
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts-export", ts(export))]
pub struct CreateTagBody {
    pub name: String,
    pub color: Option<String>,
}

#[derive(Deserialize)]
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts-export", ts(export))]
pub struct UpdateTagBody {
    pub name: String,
    pub color: String,
    /// Also rename the tags below it (`Car/Service` follows `Car`).
    #[serde(default)]
    pub branch: bool,
}

#[derive(Deserialize)]
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts-export", ts(export))]
pub struct TagMessageBody {
    pub message_uid: u32,
    pub message_folder: FolderId,
}

#[derive(Deserialize)]
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts-export", ts(export))]
pub struct BulkTagBody {
    pub messages: Vec<TagMessageRef>,
    /// False: remove the tag from the messages instead (default: add).
    #[serde(default)]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub add: Option<bool>,
}

#[derive(Deserialize)]
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts-export", ts(export))]
pub struct TagMessageRef {
    pub uid: u32,
    pub folder: FolderId,
}

#[derive(Deserialize)]
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts-export", ts(export))]
pub struct PaginationQuery {
    #[serde(default)]
    pub page: u32,
    #[serde(default = "default_per_page")]
    pub per_page: u32,
}

#[derive(Serialize)]
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts-export", ts(export))]
pub struct ListTagsResponse {
    pub tags: Vec<Tag>,
}

#[derive(Serialize)]
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts-export", ts(export))]
pub struct TagMessagesResponse {
    pub messages: Vec<MessageSummary>,
    pub total_count: u32,
    pub page: u32,
    pub per_page: u32,
}

#[derive(Serialize)]
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts-export", ts(export))]
pub struct MessageTagsResponse {
    pub tags: Vec<MessageTag>,
}

/// Answer to tagging messages.
#[derive(Serialize)]
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts-export", ts(export))]
pub struct TagMessagesResult {
    pub status: String,
    pub count: usize,
    /// The mail server refused new keywords for (some of) the messages' folders:
    /// there the tag is kept in Rav only and other mail programs don't see it.
    pub local_only: bool,
    /// Tagged by the user: the filter to suggest for it (#89), if any.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub filter_suggestion: Option<crate::filter_suggest::FilterSuggestion>,
}

// ---------------------------------------------------------------------------
// Helpers
// ---------------------------------------------------------------------------

/// What tagging messages needs: the server and the user's cache.
#[derive(Clone, Copy)]
pub(crate) struct TagCtx<'a> {
    pub imap_client: &'a dyn ImapClient,
    pub creds: &'a ImapCredentials,
    pub db_pool_manager: &'a db::pool::DbPoolManager,
    pub user_hash: &'a str,
}

/// Add or remove a tag on messages in one folder: the tag's keyword on the
/// server and in the cached flags or, where the server refuses new keywords,
/// a row in `message_tags` that only Rav sees. Returns true when the tag was
/// kept locally.
pub(crate) async fn set_tag_on_messages(
    ctx: TagCtx<'_>,
    tag: &MessageTag,
    folder: &str,
    uids: Vec<u32>,
    add: bool,
) -> Result<bool, String> {
    let TagCtx { imap_client, creds, db_pool_manager, user_hash } = ctx;
    if uids.is_empty() {
        return Ok(false);
    }
    let stored = imap_client
        .store_keywords(creds, folder, &uids, &[tag.keyword.as_str()], add)
        .await
        .map_err(|e| format!("IMAP error: {e}"))?;
    let (tag_id, keyword, folder_name) = (tag.id.clone(), tag.keyword.clone(), folder.to_string());
    db::pool::with_user_db(db_pool_manager, user_hash, move |conn| {
        if stored {
            db::tags::set_keyword_in_cache(conn, &folder_name, &uids, &keyword, add)?;
        }
        for uid in &uids {
            if !add {
                db::tags::remove_tag_from_message(conn, &tag_id, *uid, &folder_name)?;
            } else if !stored {
                db::tags::add_tag_to_message(conn, &tag_id, *uid, &folder_name)?;
            }
        }
        Ok(())
    })
    .await?;
    if !stored {
        tracing::info!(folder = %folder, "Server refuses new keywords here; tag kept in Rav only");
    }
    Ok(!stored)
}

async fn load_tag(
    db_pool_manager: &db::pool::DbPoolManager,
    user_hash: &str,
    id: &str,
) -> Result<MessageTag, AppError> {
    let id_owned = id.to_string();
    db::pool::with_user_db(db_pool_manager, user_hash, move |conn| db::tags::get_tag(conn, &id_owned))
        .await
        .map_err(|e| AppError::InternalError(format!("Database error: {e}")))?
        .ok_or_else(|| AppError::NotFound(format!("Tag '{id}' not found")))
}

/// Tag or untag messages grouped by folder; true if any folder kept it locally.
async fn tag_messages(
    ctx: TagCtx<'_>,
    tag: &MessageTag,
    messages: Vec<(u32, String)>,
    add: bool,
) -> Result<bool, AppError> {
    let mut by_folder: std::collections::BTreeMap<String, Vec<u32>> = std::collections::BTreeMap::new();
    for (uid, folder) in messages {
        by_folder.entry(folder).or_default().push(uid);
    }
    let mut local_only = false;
    for (folder, uids) in by_folder {
        local_only |= set_tag_on_messages(ctx, tag, &folder, uids, add)
            .await
            .map_err(AppError::ServiceUnavailable)?;
    }
    Ok(local_only)
}

/// Build a `MessageSummary` from a cached message and its tags.
fn build_summary(
    m: db::messages::CachedMessage,
    tags: Vec<MessageTag>,
) -> MessageSummary {
    let unread = if m.flags.contains("\\Seen") { 0 } else { 1 };
    MessageSummary {
        uid: m.uid,
        // Placeholder - callers overwrite folder_id with an encrypted token
        // before serializing (the plaintext must never reach the response).
        folder_id: FolderId::default(),
        folder_name: m.folder,
        subject: m.subject,
        from_address: m.from_address,
        from_name: m.from_name,
        to_addresses: m.to_addresses,
        date: m.date,
        flags: m.flags,
        size: m.size,
        has_attachments: m.has_attachments,
        snippet: m.snippet,
        reaction: m.reaction,
        tags,
        thread_count: 1,
        unread_count: unread,
        fetched_from: m.fetched_from,
    }
}

// ---------------------------------------------------------------------------
// Handlers
// ---------------------------------------------------------------------------

/// `GET /api/tags`
///
/// Also creates tags for keywords other mail programs set (see
/// `db::tags::list_tags`).
pub async fn list_tags_handler(
    Extension(session): Extension<SessionState>,
    Extension(db_pool_manager): Extension<Arc<db::pool::DbPoolManager>>,
) -> Result<Response, AppError> {
    let tags = db::pool::with_user_db(&db_pool_manager, &session.user_hash, |conn| {
        db::tags::list_tags(conn)
    })
    .await
    .map_err(|e| AppError::InternalError(format!("Database error: {e}")))?;

    Ok(Json(ListTagsResponse { tags }).into_response())
}

/// `POST /api/tags`
pub async fn create_tag_handler(
    Extension(session): Extension<SessionState>,
    Extension(db_pool_manager): Extension<Arc<db::pool::DbPoolManager>>,
    Json(body): Json<CreateTagBody>,
) -> Result<Response, AppError> {
    let name = body.name.trim().to_string();
    if name.is_empty() {
        return Err(AppError::BadRequest("Tag name is required".to_string()).with_code(crate::error::codes::NAME_REQUIRED));
    }

    let color = body.color.clone().unwrap_or_else(|| crate::tag_keywords::DEFAULT_TAG_COLOR.to_string());

    let id = Uuid::new_v4().to_string();
    let keyword = db::pool::with_user_db(&db_pool_manager, &session.user_hash, {
        let id = id.clone();
        let name = name.clone();
        let color = color.clone();
        move |conn| db::tags::create_tag(conn, &id, &name, &color)
    })
    .await
    .map_err(|e| AppError::InternalError(format!("Database error: {e}")))?;

    Ok(Json(serde_json::json!({ "id": id, "name": name, "color": color, "keyword": keyword })).into_response())
}

/// `PUT /api/tags/{id}`
///
/// Renames or recolors a tag (with `branch`, renames the tags below it too).
/// Only the display name changes: its keyword on the server stays the same,
/// so no message is touched and other mail programs keep their tag.
pub async fn update_tag_handler(
    Extension(session): Extension<SessionState>,
    Extension(db_pool_manager): Extension<Arc<db::pool::DbPoolManager>>,
    Path(id): Path<String>,
    Json(body): Json<UpdateTagBody>,
) -> Result<Response, AppError> {
    let name = body.name.trim().to_string();
    if name.is_empty() {
        return Err(AppError::BadRequest("Tag name is required".to_string()).with_code(crate::error::codes::NAME_REQUIRED));
    }

    let result = db::pool::with_user_db(&db_pool_manager, &session.user_hash, {
        let (id, name, color, branch) = (id.clone(), name.clone(), body.color.clone(), body.branch);
        move |conn| {
            let renamed = db::tags::rename_tag(conn, &id, &name, branch);
            if let Ok(Some(_)) = renamed {
                db::tags::set_color(conn, &id, &color)?;
            }
            Ok(renamed)
        }
    })
    .await
    .map_err(|e| AppError::InternalError(format!("Database error: {e}")))?;

    match result {
        Ok(Some(renamed)) => Ok(Json(serde_json::json!({ "id": id, "name": name, "color": body.color, "renamed": renamed })).into_response()),
        Ok(None) => Err(AppError::NotFound(format!("Tag '{id}' not found"))),
        Err(db::tags::RenameError::Exists(taken)) => Err(AppError::Status {
            status: axum::http::StatusCode::CONFLICT,
            code: crate::error::codes::TAG_EXISTS,
            message: format!("A tag named '{taken}' exists already"),
        }
        .with_code(crate::error::codes::TAG_EXISTS)
        .with_detail(taken)),
        Err(db::tags::RenameError::Db(e)) => Err(AppError::InternalError(format!("Database error: {e}"))),
    }
}

/// UIDs per `UID STORE` when a keyword is removed from a whole folder.
pub(crate) const KEYWORD_STORE_BATCH: usize = 500;

/// How long deleting a tag waits for the server before answering; the
/// removal goes on in the background after that.
const DELETE_WAIT: std::time::Duration = std::time::Duration::from_secs(3);

/// Attempts at removing a deleted tag's keyword from the server.
const REMOVAL_ATTEMPTS: u32 = 3;

/// Remove `keyword` from every message in `folder` on the server: `UID
/// SEARCH KEYWORD`, then `UID STORE -FLAGS.SILENT` in batches of
/// [`KEYWORD_STORE_BATCH`]. Returns the UIDs it was removed from.
pub(crate) async fn remove_keyword_in_folder(
    imap_client: &dyn ImapClient,
    creds: &ImapCredentials,
    folder: &str,
    keyword: &str,
) -> Result<Vec<u32>, crate::imap::client::ImapError> {
    let uids = imap_client.search_keyword(creds, folder, keyword).await?;
    for batch in uids.chunks(KEYWORD_STORE_BATCH) {
        imap_client.store_keywords(creds, folder, batch, &[keyword], false).await?;
    }
    Ok(uids)
}

/// Remove a deleted tag's keyword from every selectable folder on the server
/// and from those messages' cached flags. When every folder is done, the
/// keyword's removal mark is cleared. Returns whether it was.
pub(crate) async fn remove_keyword_everywhere(
    imap_client: &dyn ImapClient,
    creds: &ImapCredentials,
    db_pool_manager: &db::pool::DbPoolManager,
    user_hash: &str,
    keyword: &str,
) -> bool {
    let folders = match imap_client.list_folders(creds).await {
        Ok(f) => f,
        Err(e) => {
            tracing::warn!(error = %e, "Removing a deleted tag: listing folders failed");
            return false;
        }
    };
    let mut complete = true;
    let mut removed = 0usize;
    for folder in folders.iter().filter(|f| {
        !f.attributes.iter().any(|a| a.eq_ignore_ascii_case("\\Noselect") || a.eq_ignore_ascii_case("\\NonExistent"))
    }) {
        match remove_keyword_in_folder(imap_client, creds, &folder.name, keyword).await {
            Ok(uids) if uids.is_empty() => {}
            Ok(uids) => {
                removed += uids.len();
                // A sync may have brought the keyword back into the cache meanwhile.
                let (folder_name, kw) = (folder.name.clone(), keyword.to_string());
                if let Err(e) = db::pool::with_user_db(db_pool_manager, user_hash, move |conn| {
                    db::tags::set_keyword_in_cache(conn, &folder_name, &uids, &kw, false)
                })
                .await
                {
                    tracing::debug!(error = %e, "Removing a deleted tag: cache update failed");
                }
            }
            Err(e) => {
                tracing::warn!(error = %e, folder = %folder.name, "Removing a deleted tag's keyword failed here");
                complete = false;
            }
        }
    }
    if complete {
        let kw = keyword.to_string();
        if let Err(e) = db::pool::with_user_db(db_pool_manager, user_hash, move |conn| db::tags::finish_tag_removal(conn, &kw)).await {
            tracing::warn!(error = %e, "Removing a deleted tag: clearing the mark failed");
            return false;
        }
        tracing::info!(keyword = %keyword, messages = removed, "Deleted tag's keyword removed from the server");
    }
    complete
}

/// `DELETE /api/tags/{id}`
///
/// Deletes the tag in Rav at once (record, local rows, keyword in the cached
/// flags), then removes its keyword from every message on the server, also
/// ones Rav never cached: per selectable folder `UID SEARCH KEYWORD` and
/// batched `UID STORE -FLAGS`. Answers `"deleted"` when that finished within
/// a few seconds, else `"removing"` while it goes on in the background (with
/// retries). Until it is done the keyword does not come back as a tag.
pub async fn delete_tag_handler(
    Extension(session): Extension<SessionState>,
    Extension(imap_client): Extension<Arc<dyn ImapClient>>,
    Extension(db_pool_manager): Extension<Arc<db::pool::DbPoolManager>>,
    Path(id): Path<String>,
) -> Result<Response, AppError> {
    let creds = crate::routes::messages::build_creds(&session);
    let keyword = db::pool::with_user_db(&db_pool_manager, &session.user_hash, {
        let id = id.clone();
        move |conn| db::tags::start_tag_removal(conn, &id)
    })
    .await
    .map_err(|e| AppError::InternalError(format!("Database error: {e}")))?
    .ok_or_else(|| AppError::NotFound(format!("Tag '{id}' not found")))?;

    let user_hash = session.user_hash.clone();
    let mut task = tokio::spawn(async move {
        for attempt in 1..=REMOVAL_ATTEMPTS {
            if remove_keyword_everywhere(imap_client.as_ref(), &creds, &db_pool_manager, &user_hash, &keyword).await {
                return true;
            }
            if attempt < REMOVAL_ATTEMPTS {
                tokio::time::sleep(std::time::Duration::from_secs(30 * u64::from(attempt))).await;
            }
        }
        tracing::warn!(keyword = %keyword, "Gave up removing a deleted tag's keyword from the server");
        false
    });
    let done = matches!(tokio::time::timeout(DELETE_WAIT, &mut task).await, Ok(Ok(true)));
    let status = if done { "deleted" } else { "removing" };
    Ok(Json(serde_json::json!({ "status": status })).into_response())
}

/// `POST /api/tags/{id}/messages`
pub async fn tag_message_handler(
    Extension(session): Extension<SessionState>,
    Extension(config): Extension<Arc<AppConfig>>,
    Extension(imap_client): Extension<Arc<dyn ImapClient>>,
    Extension(db_pool_manager): Extension<Arc<db::pool::DbPoolManager>>,
    Path(id): Path<String>,
    Json(body): Json<TagMessageBody>,
) -> Result<Response, AppError> {
    let folder = crate::folder_cipher::FolderCipher::new(&session.folder_key).decrypt(&body.message_folder)?;
    let tag = load_tag(&db_pool_manager, &session.user_hash, &id).await?;
    let creds = crate::routes::messages::build_creds(&session);
    let messages = vec![(body.message_uid, folder)];
    let senders = filter_suggestions::senders_of(&session, &db_pool_manager, messages.clone(), Some(tag.id.clone())).await;
    let ctx = TagCtx { imap_client: imap_client.as_ref(), creds: &creds, db_pool_manager: &db_pool_manager, user_hash: &session.user_hash };
    let local_only = tag_messages(ctx, &tag, messages, true).await?;
    let filter_suggestion =
        filter_suggestions::after_user_action(&session, &config, &db_pool_manager, senders, Kind::Tag, tag.id.clone()).await;

    Ok(Json(TagMessagesResult { status: "ok".to_string(), count: 1, local_only, filter_suggestion }).into_response())
}

/// `DELETE /api/tags/{id}/messages/{folder}/{uid}`
pub async fn untag_message_handler(
    Extension(session): Extension<SessionState>,
    Extension(imap_client): Extension<Arc<dyn ImapClient>>,
    Extension(db_pool_manager): Extension<Arc<db::pool::DbPoolManager>>,
    Path((id, folder_id, uid)): Path<(String, FolderId, u32)>,
) -> Result<Response, AppError> {
    let folder = crate::folder_cipher::FolderCipher::new(&session.folder_key).decrypt(&folder_id)?;
    let tag = load_tag(&db_pool_manager, &session.user_hash, &id).await?;
    let creds = crate::routes::messages::build_creds(&session);
    let ctx = TagCtx { imap_client: imap_client.as_ref(), creds: &creds, db_pool_manager: &db_pool_manager, user_hash: &session.user_hash };
    tag_messages(ctx, &tag, vec![(uid, folder)], false).await?;

    Ok(Json(serde_json::json!({ "status": "ok" })).into_response())
}

/// `POST /api/tags/{id}/messages/bulk`: add the tag to the messages (or
/// remove it, `add: false`).
pub async fn bulk_tag_handler(
    Extension(session): Extension<SessionState>,
    Extension(config): Extension<Arc<AppConfig>>,
    Extension(imap_client): Extension<Arc<dyn ImapClient>>,
    Extension(db_pool_manager): Extension<Arc<db::pool::DbPoolManager>>,
    Path(id): Path<String>,
    Json(body): Json<BulkTagBody>,
) -> Result<Response, AppError> {
    let cipher = crate::folder_cipher::FolderCipher::new(&session.folder_key);
    let mut decrypted = Vec::with_capacity(body.messages.len());
    for msg in &body.messages {
        decrypted.push((msg.uid, cipher.decrypt(&msg.folder)?));
    }
    let count = decrypted.len();
    let add = body.add != Some(false);
    let tag = load_tag(&db_pool_manager, &session.user_hash, &id).await?;
    let creds = crate::routes::messages::build_creds(&session);
    // Tagged by hand: counted for filter suggestions (#89).
    let senders = if add {
        filter_suggestions::senders_of(&session, &db_pool_manager, decrypted.clone(), Some(tag.id.clone())).await
    } else {
        Vec::new()
    };
    let ctx = TagCtx { imap_client: imap_client.as_ref(), creds: &creds, db_pool_manager: &db_pool_manager, user_hash: &session.user_hash };
    let local_only = tag_messages(ctx, &tag, decrypted, add).await?;
    let filter_suggestion =
        filter_suggestions::after_user_action(&session, &config, &db_pool_manager, senders, Kind::Tag, tag.id.clone()).await;

    Ok(Json(TagMessagesResult { status: "ok".to_string(), count, local_only, filter_suggestion }).into_response())
}

/// `GET /api/tags/{id}/messages`
pub async fn list_tag_messages_handler(
    Extension(session): Extension<SessionState>,
    Extension(db_pool_manager): Extension<Arc<db::pool::DbPoolManager>>,
    Path(id): Path<String>,
    Query(query): Query<PaginationQuery>,
) -> Result<Response, AppError> {
    let cipher = crate::folder_cipher::FolderCipher::new(&session.folder_key);
    let tag = load_tag(&db_pool_manager, &session.user_hash, &id).await?;
    let tag_ref = db::tags::TagRef { id: tag.id, keyword: tag.keyword };

    struct TagMessagesPage {
        messages: Vec<db::messages::CachedMessage>,
        total_count: u32,
        tags_map: std::collections::HashMap<(u32, String), Vec<MessageTag>>,
    }

    let (page, per_page) = (query.page, query.per_page);
    let TagMessagesPage { messages, total_count, tags_map } = db::pool::with_user_db(&db_pool_manager, &session.user_hash, move |conn| {
        let messages = db::tags::get_messages_by_tag(conn, &tag_ref, page, per_page)?;
        let total_count = db::tags::count_messages_by_tag(conn, &tag_ref)?;

        // Batch-fetch tags for returned messages
        let message_refs: Vec<(u32, &str, &str)> =
            messages.iter().map(|m| (m.uid, m.folder.as_str(), m.flags.as_str())).collect();
        let tags_map = db::tags::get_tags_for_messages(conn, &message_refs).unwrap_or_default();

        Ok(TagMessagesPage { messages, total_count, tags_map })
    })
    .await
    .map_err(|e| AppError::InternalError(format!("Database error: {e}")))?;

    let summaries: Vec<MessageSummary> = messages
        .into_iter()
        .map(|m| {
            let msg_tags = tags_map
                .get(&(m.uid, m.folder.clone()))
                .cloned()
                .unwrap_or_default();
            let encrypted_folder = cipher.encrypt(&m.folder);
            let mut summary = build_summary(m, msg_tags);
            summary.folder_id = encrypted_folder;
            summary
        })
        .collect();

    Ok(Json(TagMessagesResponse {
        messages: summaries,
        total_count,
        page: query.page,
        per_page: query.per_page,
    })
    .into_response())
}

/// `GET /api/messages/{folder}/{uid}/tags`
pub async fn get_message_tags_handler(
    Extension(session): Extension<SessionState>,
    Extension(db_pool_manager): Extension<Arc<db::pool::DbPoolManager>>,
    Path((folder_id, uid)): Path<(FolderId, u32)>,
) -> Result<Response, AppError> {
    let folder = crate::folder_cipher::FolderCipher::new(&session.folder_key).decrypt(&folder_id)?;

    let tags = db::pool::with_user_db(&db_pool_manager, &session.user_hash, move |conn| {
        db::tags::get_message_tags(conn, uid, &folder)
    })
    .await
    .map_err(|e| AppError::InternalError(format!("Database error: {e}")))?;

    Ok(Json(MessageTagsResponse { tags }).into_response())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::imap::client::mock::MockImapClient;

    fn creds() -> ImapCredentials {
        ImapCredentials { host: "imap.example.com".into(), port: 993, tls: true, email: "a@example.com".into(), password: "x".into() }
    }

    #[tokio::test]
    async fn keyword_removal_searches_then_stores_in_batches() {
        let mock = MockImapClient::new().with_server_keyword("INBOX", "kvitton", 1..=1200).with_server_keyword("INBOX", "other", [3]);
        let uids = remove_keyword_in_folder(&mock, &creds(), "INBOX", "kvitton").await.unwrap();
        assert_eq!(uids.len(), 1200);
        let stores = mock.keyword_stores.lock().unwrap().clone();
        let sizes: Vec<usize> = stores.iter().map(|s| s.1.len()).collect();
        assert_eq!(sizes, [KEYWORD_STORE_BATCH, KEYWORD_STORE_BATCH, 200]);
        assert!(stores.iter().all(|s| s.0 == "INBOX" && s.2 == ["kvitton"] && !s.3));
        assert_eq!(stores[1].1.first(), Some(&501));
        // Gone now; other keywords untouched.
        assert!(mock.search_keyword(&creds(), "INBOX", "kvitton").await.unwrap().is_empty());
        assert_eq!(mock.search_keyword(&creds(), "INBOX", "other").await.unwrap(), [3]);
        // Nothing to do: no STORE at all.
        assert!(remove_keyword_in_folder(&mock, &creds(), "INBOX", "kvitton").await.unwrap().is_empty());
        assert_eq!(mock.keyword_stores.lock().unwrap().len(), 3);
    }
}
