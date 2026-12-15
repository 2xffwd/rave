use std::sync::Arc;

use axum::extract::{Path, Query};
use axum::response::{IntoResponse, Response};
use axum::{Extension, Json};

pub mod types;
pub mod invite;
pub mod inline_image;
pub mod unsubscribe;
pub mod office_preview;
pub mod heic_preview;
pub mod attachment_thumb;
pub mod raw;
pub mod mbox;
pub mod sender_trust;
use types::*;

use crate::auth::session::SessionState;
use crate::config::AppConfig;
use crate::db;
use crate::db::folders::UpsertFolderParams;
use crate::db::messages::{CacheMessageBodyParams, UpsertMessageParams};
use crate::email_theme;
use crate::error::AppError;
use crate::folder_cipher::FolderId;
use crate::imap::client::{ImapClient, ImapCredentials};
use crate::search::engine::{IndexableMessage, SearchEngine};

// ---------------------------------------------------------------------------
// Helper: build IMAP credentials from session + config
// ---------------------------------------------------------------------------

pub(crate) fn build_creds(session: &SessionState) -> ImapCredentials {
    session.imap_creds()
}

// ---------------------------------------------------------------------------
// Helper: validate IMAP flags from client input
// ---------------------------------------------------------------------------

/// Returns `true` if `flag` is a syntactically valid IMAP flag.
///
/// Accepts RFC 3501 system flags (`\Seen`, `\Answered`, `\Flagged`,
/// `\Deleted`, `\Draft`, `\Recent`) and keyword atoms (`Junk`,
/// `$Forwarded`, `$MDNSent`, etc.).
///
/// This is a restricted safe subset of the RFC 3501 §9 atom grammar:
/// an optional leading `\` followed by `[A-Za-z0-9$_\-.+]`, capped at
/// 64 characters. The cap is well above any flag seen in practice and
/// keeps the set narrow enough to exclude whitespace, parentheses, and
/// control characters without needing to enumerate every RFC exclusion.
fn is_valid_flag(flag: &str) -> bool {
    if flag.is_empty() || flag.len() > 64 {
        return false;
    }
    // Strip optional leading backslash (system flags like \Seen).
    let atom = flag.strip_prefix('\\').unwrap_or(flag);
    !atom.is_empty()
        && atom
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'$' | b'_' | b'-' | b'+' | b'.'))
}

fn validate_flags(flags: &[String]) -> Result<(), AppError> {
    for flag in flags {
        if !is_valid_flag(flag) {
            return Err(AppError::BadRequest("invalid flag".to_string()));
        }
    }
    Ok(())
}

fn cipher_for(session: &SessionState) -> crate::folder_cipher::FolderCipher {
    crate::folder_cipher::FolderCipher::new(&session.folder_key)
}

// ---------------------------------------------------------------------------
// Handlers
// ---------------------------------------------------------------------------

/// How many seconds a folder's message cache is considered fresh.
const FOLDER_MESSAGES_TTL_SECS: u32 = 30;

/// Result of the pre-IMAP cache check in `list_messages`.
struct InitialFolderCheck {
    folder_fresh: bool,
    cached_uid_validity: u32,
    cached_count: u32,
    folder_invalidated: bool,
}

/// What `list_messages` should do after the post-IMAP-status DB update, once
/// it knows whether a sync is needed and (if so) which kind.
enum SyncOutcome {
    /// No cached messages at all: caller should fetch recent headers via IMAP
    /// and then call `finish_cold_start_sync`.
    ColdStart,
    /// Some cached data exists; the sync worker was poked to catch up.
    StalePoke,
    /// Cache is already up to date.
    NoSyncNeeded,
}

/// `GET /api/folders/:folder/messages?page=0&per_page=50`
///
/// Returns paginated messages using a cache-first strategy:
/// 1. If the folder was synced within `FOLDER_MESSAGES_TTL_SECS`, serve from cache.
/// 2. If it has cached mail, serve that too and wake the sync worker, whose
///    changes reach the client over the WebSocket.
/// 3. Otherwise (never loaded, invalidated, or `refresh=true`) do a lightweight
///    IMAP SELECT to check for new messages and sync only what's new first.
pub async fn list_messages(
    Extension(session): Extension<SessionState>,
    services: super::AppServices,
    Path(folder_id): Path<FolderId>,
    Query(query): Query<ListMessagesQuery>,
) -> Result<Response, AppError> {
    let super::AppServices {
        imap_client,
        search_engine,
        sync_worker_manager,
        db_pool_manager,
        ..
    } = services;
    let folder = cipher_for(&session).decrypt(&folder_id)?;
    let range = query.date_range()?;
    let source = query.list_source()?;
    let quick = (query.unread, query.flagged, query.has_attachment);
    let mut syncing = false;

    // Check the cache and, if the folder isn't fresh, gather what we need to
    // decide whether/how to sync. Kept in its own pooled connection block
    // since the IMAP round-trip below can't happen while holding a connection.
    let initial = {
        let folder = folder.clone();
        let refresh = query.refresh;
        db::pool::with_user_db(&db_pool_manager, &session.user_hash, move |conn| {
            let folder_fresh = !refresh && db::folders::is_folder_fresh(conn, &folder, FOLDER_MESSAGES_TTL_SECS)?;
            if folder_fresh {
                return Ok(InitialFolderCheck {
                    folder_fresh: true,
                    cached_uid_validity: 0,
                    cached_count: 0,
                    folder_invalidated: false,
                });
            }

            let cached_folder = db::folders::get_folder(conn, &folder)?;
            let cached_uid_validity = cached_folder.as_ref().map(|f| f.uid_validity).unwrap_or(0);

            // Ensure the folder exists in the folders table (for FK constraint).
            if cached_folder.is_none() {
                db::folders::upsert_folder(conn, UpsertFolderParams { name: &folder, delimiter: None, parent: None, flags_csv: "", is_subscribed: true, total_count: 0, unread_count: 0, uid_validity: 0, highest_modseq: 0 })?;
            }

            let cached_count = db::messages::count_messages(conn, &folder)?;
            let folder_invalidated = db::folders::is_folder_messages_invalidated(conn, &folder).unwrap_or(false);

            Ok(InitialFolderCheck {
                folder_fresh: false,
                cached_uid_validity,
                cached_count,
                folder_invalidated,
            })
        })
        .await
        .map_err(|e| AppError::InternalError(format!("Database error: {e}")))?
    };

    // A folder with cached mail is served from the cache at once; the sync
    // worker checks the server (STATUS, new mail, flags, expunges, UIDVALIDITY)
    // and announces changes over the WebSocket, which refetches the list.
    // Waiting for an IMAP round trip here held up every folder switch. A
    // folder never loaded, invalidated, or explicitly refreshed still syncs
    // before answering.
    let serve_cached = !initial.folder_fresh
        && !query.refresh
        && initial.cached_count > 0
        && initial.cached_uid_validity != 0
        && !initial.folder_invalidated;
    if serve_cached {
        let creds = build_creds(&session);
        sync_worker_manager
            .ensure_worker(session.user_hash.clone(), creds)
            .notify_one();
    } else if !initial.folder_fresh {
        let creds = build_creds(&session);

        // Do a lightweight IMAP SELECT to get folder status.
        let status = imap_client
            .folder_status(&creds, &folder)
            .await
            .map_err(|e| AppError::ServiceUnavailable(format!("IMAP error: {e}")))?;

        tracing::info!(
            folder = %folder,
            cached_uid_validity = initial.cached_uid_validity,
            imap_uid_validity = status.uid_validity,
            cached_count = initial.cached_count,
            imap_exists = status.exists,
            "list_messages: folder status check"
        );

        let needs_full_sync = initial.cached_uid_validity != 0
            && initial.cached_uid_validity != status.uid_validity;

        // Apply the UIDVALIDITY/no-sync-needed bookkeeping and figure out
        // which sync path to take. The cold-start path needs another IMAP
        // round-trip before it can finish writing, so it's completed outside
        // this connection block.
        let outcome = {
            let folder = folder.clone();
            db::pool::with_user_db(&db_pool_manager, &session.user_hash, move |conn| {
                if needs_full_sync {
                    tracing::info!(folder = %folder, "UIDVALIDITY changed, clearing cache");
                    db::messages::delete_folder_messages(conn, &folder)?;
                }

                let needs_sync = needs_full_sync
                    || initial.cached_count == 0
                    || status.exists != initial.cached_count
                    || initial.folder_invalidated;

                if !needs_sync {
                    // No sync needed but still update the timestamp so TTL resets.
                    db::folders::update_folder_status(conn, &folder, status.uid_validity, status.exists)?;
                    return Ok(SyncOutcome::NoSyncNeeded);
                }

                // Cold start: no cached messages at all — fetch the ~100 most
                // recent synchronously for a fast first paint, then
                // background-sync the rest.
                if (needs_full_sync || initial.cached_count == 0) && status.exists > 0 {
                    return Ok(SyncOutcome::ColdStart);
                }

                // Stale cache: we have some cached data. This is the same
                // "find new mail past the cache" job the sync worker already
                // does on every wake-up, so just poke it instead of running
                // a second, uncoordinated fetch here.
                db::folders::update_folder_status(conn, &folder, status.uid_validity, status.exists)?;
                Ok(SyncOutcome::StalePoke)
            })
            .await
            .map_err(|e| AppError::InternalError(format!("Database error: {e}")))?
        };

        match outcome {
            SyncOutcome::ColdStart => {
                let recent_start = status.uid_next.saturating_sub(100).max(1);
                let recent_range = format!("{recent_start}:*");

                tracing::info!(folder = %folder, uid_range = %recent_range, "Partial sync: fetching recent headers");

                // A message whose BODYSTRUCTURE the IMAP parser rejects aborts the
                // whole FETCH; retry without it so the folder still opens.
                let headers = match imap_client.fetch_headers(&creds, &folder, &recent_range).await {
                    Ok(headers) => headers,
                    Err(e) => {
                        tracing::warn!(folder = %folder, error = %e, "Partial sync: header fetch failed, retrying without BODYSTRUCTURE");
                        imap_client
                            .fetch_headers_basic(&creds, &folder, &recent_range)
                            .await
                            .map_err(|e| AppError::ServiceUnavailable(format!("IMAP error: {e}")))?
                    }
                };

                tracing::info!(folder = %folder, fetched = headers.len(), "Partial sync: fetched recent headers");

                {
                    let folder = folder.clone();
                    let search_engine = search_engine.clone();
                    let user_hash = session.user_hash.clone();
                    db::pool::with_user_db(&db_pool_manager, &session.user_hash, move |conn| {
                        upsert_and_index_headers(conn, &folder, &headers, &search_engine, &user_hash)?;

                        // Update folder metadata with UIDVALIDITY and partial count.
                        db::folders::update_folder_status(conn, &folder, status.uid_validity, status.exists)?;
                        db::folders::refresh_unread_count(conn, &folder)?;
                        Ok(())
                    })
                    .await
                    .map_err(|e| AppError::InternalError(format!("Database error: {e}")))?;
                }

                // The sync worker backfills the older headers in batches.
                if recent_start > 1 {
                    sync_worker_manager
                        .ensure_worker(session.user_hash.clone(), creds)
                        .notify_one();
                    syncing = true;
                }
            }
            SyncOutcome::StalePoke => {
                sync_worker_manager
                    .ensure_worker(session.user_hash.clone(), creds)
                    .notify_one();
                syncing = true;
            }
            SyncOutcome::NoSyncNeeded => {}
        }
    }

    // Query paginated threaded results from cache.
    struct PageResult {
        threaded: Vec<db::messages::ThreadedMessage>,
        total_count: u32,
        tags_map: std::collections::HashMap<(u32, String), Vec<db::tags::MessageTag>>,
        folder_unread: u32,
    }

    let PageResult { threaded, total_count, tags_map, folder_unread } = {
        let folder = folder.clone();
        db::pool::with_user_db(&db_pool_manager, &session.user_hash, move |conn| {
            let source = match source {
                None => None,
                Some(ListSource::Direct) => Some(String::new()),
                Some(ListSource::Account(id)) => match db::fetch_accounts::get_account(conn, id)? {
                    Some(a) => Some(crate::fetch::deliver::fetched_from_value(&a.name)),
                    None => return Ok(None),
                },
            };
            let filter = db::messages::ListFilter { range, source, unread: quick.0, flagged: quick.1, has_attachments: quick.2 };
            let (threaded, total_count) = if query.threads {
                let threaded = db::messages::get_threaded_messages_in(conn, &folder, filter.clone(), query.page, query.per_page)?;
                let total_count = db::messages::count_threads_in(conn, &folder, filter.clone())?;

                // For Drafts, keep total_count in sync with thread count so the folder
                // badge matches the list (raw IMAP EXISTS inflates it when phantom
                // copies exist). Not from one year's or a filtered list.
                if filter.is_all()
                    && let Ok(Some(f)) = db::folders::get_folder(conn, &folder)
                    && f.flags.contains("\\Drafts") {
                        let _ = db::folders::set_folder_total_count(conn, &folder, total_count);
                    }
                (threaded, total_count)
            } else {
                // Conversation view off: every message on its own row.
                let threaded = db::messages::get_messages_in(conn, &folder, filter.clone(), query.page, query.per_page)?
                    .into_iter()
                    .map(db::messages::ThreadedMessage::single)
                    .collect();
                (threaded, db::messages::count_messages_in(conn, &folder, filter)?)
            };

            // Batch-fetch tags for all messages in this page.
            let message_refs: Vec<(u32, &str, &str)> =
                threaded.iter().map(|t| (t.msg.uid, t.msg.folder.as_str(), t.msg.flags.as_str())).collect();
            let tags_map = db::tags::get_tags_for_messages(conn, &message_refs).unwrap_or_default();

            // The folder's count from the same cache as the rows' unread
            // dots, counted as the folder list counts it.
            if !db::folders::is_folder_messages_invalidated(conn, &folder)? {
                db::folders::refresh_unread_count(conn, &folder)?;
            }
            let folder_unread = db::folders::get_folder(conn, &folder)?.map_or(0, |f| f.unread_count);

            Ok(Some(PageResult { threaded, total_count, tags_map, folder_unread }))
        })
        .await
        .map_err(|e| AppError::InternalError(format!("Database error: {e}")))?
        // An account that is not (or no longer) connected.
        .ok_or_else(|| AppError::NotFound("No such account".to_string()))?
    };

    tracing::info!(
        folder = %folder,
        total_count = total_count,
        page_messages = threaded.len(),
        page = query.page,
        per_page = query.per_page,
        year = ?query.year,
        "list_messages: returning results"
    );

    let cipher = cipher_for(&session);
    let summaries: Vec<MessageSummary> = threaded
        .into_iter()
        .map(|t| {
            let msg_tags = tags_map
                .get(&(t.msg.uid, t.msg.folder.clone()))
                .cloned()
                .unwrap_or_default();
            MessageSummary {
                uid: t.msg.uid,
                folder_id: cipher.encrypt(&t.msg.folder),
                folder_name: t.msg.folder.clone(),
                subject: t.msg.subject,
                from_address: t.msg.from_address,
                from_name: t.msg.from_name,
                to_addresses: t.msg.to_addresses,
                date: t.msg.date,
                flags: t.msg.flags,
                size: t.msg.size,
                has_attachments: t.msg.has_attachments,
                snippet: t.msg.snippet,
                reaction: t.msg.reaction,
                tags: msg_tags,
                thread_count: t.thread_count,
                unread_count: t.unread_count,
                fetched_from: t.msg.fetched_from,
            }
        })
        .collect();

    Ok(Json(ListMessagesResponse {
        messages: summaries,
        total_count,
        page: query.page,
        per_page: query.per_page,
        syncing,
        folder_unread,
    })
    .into_response())
}

/// `GET /api/folders/:folder/years?tz_offset=60`
///
/// Archive by year: the years the folder's cached messages are dated in
/// (newest first, only years with mail), each with its message and unread
/// counts, counted in the user's time zone. Answered from the cache alone; a
/// folder whose cache is not complete yet (`complete: false`) wakes the sync
/// worker, which backfills the missing headers and announces them over the
/// WebSocket, and the client asks again.
pub async fn list_folder_years(
    Extension(session): Extension<SessionState>,
    services: super::AppServices,
    Path(folder_id): Path<FolderId>,
    Query(query): Query<FolderYearsQuery>,
) -> Result<Response, AppError> {
    let folder = cipher_for(&session).decrypt(&folder_id)?;
    let tz = validate_tz_offset(query.tz_offset)?;
    let response = db::pool::with_user_db(&services.db_pool_manager, &session.user_hash, move |conn| {
        let years = db::messages::count_by_year(conn, &folder, tz)?;
        let cached_count: u32 = years.iter().map(|y| y.count).sum();
        let server = db::folders::get_folder(conn, &folder)?;
        // Never checked against the server (uid_validity 0): not known to be complete.
        let complete = server.as_ref().is_some_and(|f| f.uid_validity != 0 && cached_count >= f.total_count);
        let total_count = server.map(|f| f.total_count).unwrap_or(0).max(cached_count);
        Ok(FolderYearsResponse { years, cached_count, total_count, complete })
    })
    .await
    .map_err(|e| AppError::InternalError(format!("Database error: {e}")))?;

    if !response.complete {
        let creds = build_creds(&session);
        services.sync_worker_manager.ensure_worker(session.user_hash.clone(), creds).notify_one();
    }
    Ok(Json(response).into_response())
}

/// `GET /api/folders/:folder/sources`
///
/// Per-account inbox: the connected accounts whose mail is delivered into the
/// folder (no "deliver to folder" of their own, or this one), each with its
/// unread messages there, and the unread mail that arrived directly. From the
/// cache's `fetched_from` (V085), on indexes.
pub async fn list_folder_sources(
    Extension(session): Extension<SessionState>,
    services: super::AppServices,
    Path(folder_id): Path<FolderId>,
) -> Result<Response, AppError> {
    let folder = cipher_for(&session).decrypt(&folder_id)?;
    let response = db::pool::with_user_db(&services.db_pool_manager, &session.user_hash, move |conn| {
        let (unread, unknown) = db::messages::unread_by_source(conn, &folder)?;
        let accounts = db::fetch_accounts::list_accounts(conn)?
            .into_iter()
            .filter(|a| a.delivers_into(&folder))
            .map(|a| SourceAccount {
                unread: unread.get(&crate::fetch::deliver::fetched_from_value(&a.name)).copied().unwrap_or(0),
                id: a.id,
                name: a.name,
                username: a.username,
                auth: a.auth,
                host: a.host,
            })
            .collect();
        Ok(FolderSourcesResponse { accounts, direct_unread: unread.get("").copied().unwrap_or(0), unknown })
    })
    .await
    .map_err(|e| AppError::InternalError(format!("Database error: {e}")))?;
    Ok(Json(response).into_response())
}

// ---------------------------------------------------------------------------
// Helpers for eager loading
// ---------------------------------------------------------------------------

/// Upsert fetched headers into the database and index them for search.
pub(crate) fn upsert_and_index_headers(
    conn: &rusqlite::Connection,
    folder: &str,
    headers: &[crate::imap::types::ImapMessageHeader],
    search_engine: &Arc<SearchEngine>,
    user_hash: &str,
) -> Result<(), String> {
    // One transaction (one commit) for the whole batch; an error rolls it back.
    let direction = db::folders::mail_direction(conn, folder);
    let tx = crate::db::write_tx(conn).map_err(|e| format!("Database error: {e}"))?;
    // Which connected account each message belongs to (`fetch::source`).
    let sources = crate::fetch::source::SourceMatcher::load(conn, folder).unwrap_or_default();
    for header in headers {
        let from_address = header.from.first().map(|a| a.address.as_str()).unwrap_or("");
        let from_name = header.from.first().and_then(|a| a.name.as_deref()).unwrap_or("");
        let to_json = serde_json::to_string(&header.to).unwrap_or_else(|_| "[]".to_string());
        let cc_json = serde_json::to_string(&header.cc).unwrap_or_else(|_| "[]".to_string());
        let subject = header.subject.as_deref().unwrap_or("");
        let date = header.date.as_deref().unwrap_or("");
        let flags_csv = header.flags.join(",");

        db::messages::upsert_message(conn, folder, header.uid, UpsertMessageParams { message_id: header.message_id.as_deref(), in_reply_to: header.in_reply_to.as_deref(), references_header: header.references.as_deref(), subject, from_address, from_name, to_json: &to_json, cc_json: &cc_json, date, date_epoch: header.date_epoch, flags_csv: &flags_csv, size: header.size, has_attachments: header.has_attachments, snippet: "", reaction: header.reaction.as_deref() })
        .map_err(|e| format!("Database error: {e}"))?;
        let source = crate::fetch::source::SourceFacts::from_header(header).map(|f| sources.classify(&f));
        db::messages::set_fetched_from(conn, folder, header.uid, source.as_deref())?;

        // Populate denormalized known_addresses table.
        db::contacts::populate_known_addresses(conn, from_address, from_name, &to_json, &cc_json, header.date_epoch, direction)
            .map_err(|e| format!("Known addresses error: {e}"))?;
    }
    tx.commit().map_err(|e| format!("Database error: {e}"))?;

    // Index for search (skip Spam/Junk/Trash).
    if !headers.is_empty()
        && !crate::folder_kind::is_excluded(user_hash, folder)
        && let Ok(user_index) = search_engine.open_user_index(user_hash)
    {
        let indexable: Vec<IndexableMessage> = headers
            .iter()
            .map(|h| {
                let from_address = h.from.first().map(|a| a.address.as_str()).unwrap_or("");
                let from_name = h.from.first().and_then(|a| a.name.as_deref()).unwrap_or("");
                let subject = h.subject.as_deref().unwrap_or("");
                let to_json = serde_json::to_string(&h.to).unwrap_or_else(|_| "[]".to_string());
                IndexableMessage {
                    uid: h.uid,
                    folder: folder.to_string(),
                    subject: subject.to_string(),
                    from_address: from_address.to_string(),
                    from_name: from_name.to_string(),
                    to_addresses: to_json,
                    body_text: String::new(),
                    date_epoch: h.date_epoch,
                    has_attachments: h.has_attachments,
                    attachments: None,
                }
            })
            .collect();
        let _ = user_index.index_messages_batch(&indexable);
    }

    Ok(())
}

/// Request body for `POST /api/messages/by-message-id`.
#[derive(serde::Deserialize)]
pub(crate) struct ByMessageIdRequest {
    pub(crate) message_id: String,
}

/// Resolved message body, either read from cache or freshly fetched from IMAP.
struct BodyData {
    body_html: Option<String>,
    body_text: Option<String>,
    attachments: Vec<AttachmentMeta>,
    raw_headers: String,
    email_theme: Option<i32>,
    pgp_status: Option<crate::imap::types::PgpMessageStatus>,
    /// Key of the message's inline parts (`""`: none).
    inline_key: String,
}

/// Builds a fallback `CachedMessage` by parsing `raw_headers` directly, used
/// when the message header hasn't been synced into the messages table yet
/// (e.g. DB was cleared and sync is still running).
/// Whether a message with these headers is OpenPGP/MIME (RFC 3156):
/// multipart/encrypted or multipart/signed with the PGP protocol.
fn is_pgp_mime(raw_headers: &str) -> bool {
    use mail_parser::MimeHeaders;
    let raw = format!("{}\r\n\r\n", raw_headers.trim_end());
    let Some(parsed) = mail_parser::MessageParser::default().parse(raw.as_bytes()) else {
        return false;
    };
    let Some(ct) = parsed.content_type() else { return false };
    ct.ctype().eq_ignore_ascii_case("multipart")
        && match (ct.subtype(), ct.attribute("protocol")) {
            (Some(sub), Some(protocol)) => {
                (sub.eq_ignore_ascii_case("encrypted") && protocol.eq_ignore_ascii_case("application/pgp-encrypted"))
                    || (sub.eq_ignore_ascii_case("signed") && protocol.eq_ignore_ascii_case("application/pgp-signature"))
            }
            _ => false,
        }
}

fn build_synthetic_message(uid: u32, folder: &str, raw_headers: &str, attachments_len: usize) -> db::messages::CachedMessage {
    let parsed = mail_parser::MessageParser::default().parse(raw_headers.as_bytes());
    let subject = parsed.as_ref().and_then(|p| p.subject().map(|s| s.to_string())).unwrap_or_default();
    let (from_address, from_name) = parsed.as_ref()
        .and_then(|p| p.from())
        .and_then(|addr| match addr {
            mail_parser::Address::List(addrs) => addrs.first().map(|a| {
                (
                    a.address.as_ref().map(|s| s.to_string()).unwrap_or_default(),
                    a.name.as_ref().map(|s| s.to_string()).unwrap_or_default(),
                )
            }),
            _ => None,
        })
        .unwrap_or_default();
    let date = parsed.as_ref().and_then(|p| p.date()).map(|d| {
        let sign = if d.tz_before_gmt { '-' } else { '+' };
        format!("{:04}-{:02}-{:02}T{:02}:{:02}:{:02}{}{:02}:{:02}",
            d.year, d.month, d.day, d.hour, d.minute, d.second, sign, d.tz_hour, d.tz_minute)
    }).unwrap_or_default();

    db::messages::CachedMessage {
        uid,
        folder: folder.to_string(),
        message_id: parsed.as_ref().and_then(|p| p.message_id().map(|s| format!("<{s}>"))),
        in_reply_to: parsed.as_ref().and_then(|p| p.in_reply_to().as_text().map(|s| format!("<{s}>"))),
        references_header: parsed.as_ref().and_then(|p| {
            let val = p.references();
            val.as_text_list()
                .map(|list| list.iter().map(|s| format!("<{s}>")).collect::<Vec<_>>().join(" "))
                .or_else(|| val.as_text().map(|s| format!("<{s}>")))
        }),
        subject,
        from_address,
        from_name,
        to_addresses: String::from("[]"),
        cc_addresses: String::from("[]"),
        // No arrival time here: a far-future Date is listed as now.
        date_epoch: crate::db::messages::effective_date_epoch(crate::db::messages::parse_date_epoch(&date), None, chrono::Utc::now().timestamp()),
        fetched_from: None,
        date,
        flags: String::new(),
        size: 0,
        has_attachments: attachments_len > 0,
        snippet: String::new(),
        reaction: None,
    }
}

/// `POST /api/messages/by-message-id`
///
/// Looks up a message by its Message-ID header in the local cache, then fetches
/// and returns the full message detail. Used to reconstruct reply quote context
/// when reopening a draft that has `in_reply_to` set.
/// The message_id is in the POST body to keep it out of server access logs.
pub async fn get_message_by_message_id(
    session: Extension<SessionState>,
    config: Extension<Arc<AppConfig>>,
    imap_client: Extension<Arc<dyn ImapClient>>,
    search_engine: Extension<Arc<SearchEngine>>,
    db_pool_manager: Extension<Arc<db::pool::DbPoolManager>>,
    link_proxy: Option<Extension<Arc<crate::link_proxy::LinkProxySecret>>>,
    Json(body): Json<ByMessageIdRequest>,
) -> Result<Response, AppError> {
    let message_id = body.message_id.clone();
    let (folder, uid) = db::pool::with_user_db(&db_pool_manager, &session.user_hash, move |conn| {
        db::messages::find_by_message_id(conn, &message_id)
    })
    .await
    .map_err(|e| AppError::InternalError(format!("Database error: {e}")))?
    .ok_or_else(|| AppError::NotFound("Message not found".to_string()))?;

    // Encrypt the folder so get_message can decrypt it cleanly through the normal path.
    let encrypted_folder = cipher_for(&session).encrypt(&folder);
    get_message(session, config, imap_client, search_engine, db_pool_manager, link_proxy, Path((encrypted_folder, uid))).await
}

/// `GET /api/messages/:folder/:uid`
///
/// Returns the full message detail including body and attachment metadata.
/// Fetches from IMAP and caches if not already cached: never fetched yet, or
/// dropped by the body cache policy (`crate::body_cache`). Either way the
/// message counts as opened now, which keeps its body cached for a while.
/// A cached message as a member of a conversation.
fn thread_message(cipher: &crate::folder_cipher::FolderCipher, m: db::messages::CachedMessage) -> ThreadMessage {
    ThreadMessage {
        uid: m.uid,
        folder_id: cipher.encrypt(&m.folder),
        folder_name: m.folder,
        message_id: m.message_id,
        in_reply_to: m.in_reply_to,
        subject: m.subject,
        from_address: m.from_address,
        from_name: m.from_name,
        to_addresses: m.to_addresses,
        cc_addresses: m.cc_addresses,
        date: m.date,
        flags: m.flags,
        size: m.size,
        has_attachments: m.has_attachments,
        snippet: m.snippet,
    }
}

/// The conversation of a cached message across folders, oldest first; `None`
/// when the message is not in the cache.
pub(crate) fn thread_members(conn: &rusqlite::Connection, folder: &str, uid: u32) -> Result<Option<Vec<db::messages::CachedMessage>>, String> {
    let Some(msg) = db::messages::get_single_message(conn, folder, uid)? else {
        return Ok(None);
    };
    let thread = match msg.message_id.as_deref().filter(|id| !id.is_empty()) {
        Some(id) => db::messages::get_full_thread(conn, id, msg.references_header.as_deref())?,
        None => vec![],
    };
    // The message itself is always a member (a thread lookup by
    // Message-ID that misses it would leave it out).
    Ok(Some(if thread.iter().any(|m| m.uid == msg.uid && m.folder == msg.folder) { thread } else { vec![msg] }))
}

/// `GET /api/messages/{folder}/{uid}/thread`: the message's conversation
/// across folders, oldest first, as the reading pane's `thread` lists it, from
/// the cache only. For the message list's expanded conversations: unlike
/// opening the message it fetches no body and notes nothing (no `\Seen`, no
/// body-cache "opened" time). A message without a Message-ID is a
/// conversation of its own; one not in the cache is 404.
pub async fn get_thread(
    Extension(session): Extension<SessionState>,
    Extension(db_pool_manager): Extension<Arc<db::pool::DbPoolManager>>,
    Path((folder_id, uid)): Path<(FolderId, u32)>,
) -> Result<Json<ThreadResponse>, AppError> {
    let cipher = cipher_for(&session);
    let folder = cipher.decrypt(&folder_id)?;
    let members = {
        let folder = folder.clone();
        db::pool::with_user_db(&db_pool_manager, &session.user_hash, move |conn| thread_members(conn, &folder, uid))
        .await
        .map_err(AppError::InternalError)?
    };
    let members = members.ok_or_else(|| AppError::NotFound(format!("Message UID {uid} not found in folder {folder}")))?;
    Ok(Json(ThreadResponse { thread: members.into_iter().map(|m| thread_message(&cipher, m)).collect() }))
}

/// `POST /api/messages/{folder}/conversations`: the messages the selected
/// rows of a folder's list stand for with conversations on, so that acting
/// on a conversation's row (delete, move, mark read) takes all of its
/// messages in the folder, not only the newest. From the cache; grouped as
/// the list groups them, and only those the list's filters (`list`) let
/// through. UIDs no longer in the folder come back in `missing`.
pub async fn conversation_uids(
    Extension(session): Extension<SessionState>,
    Extension(db_pool_manager): Extension<Arc<db::pool::DbPoolManager>>,
    Path(folder_id): Path<FolderId>,
    Json(body): Json<ConversationUidsRequest>,
) -> Result<Json<ConversationUidsResponse>, AppError> {
    let folder = cipher_for(&session).decrypt(&folder_id)?;
    let query = crate::routes::bulk_jobs::parse_list(&body.list)?;
    let (uids, missing) = db::pool::with_user_db(&db_pool_manager, &session.user_hash, move |conn| {
        match crate::routes::bulk_jobs::list_filter(conn, &query)? {
            Some(filter) => db::messages::conversation_uids_in(conn, &folder, filter, &body.uids),
            // A connected account no longer there: just the rows themselves.
            None => {
                let found = db::messages::filter_existing_uids(conn, &folder, &body.uids)?;
                let (mut uids, mut missing): (Vec<u32>, Vec<u32>) = body.uids.iter().partition(|u| found.contains(u));
                uids.dedup();
                missing.sort_unstable();
                missing.dedup();
                Ok((uids, missing))
            }
        }
    })
    .await
    .map_err(|e| AppError::InternalError(format!("Database error: {e}")))?;
    Ok(Json(ConversationUidsResponse { uids, missing }))
}

pub async fn get_message(
    Extension(session): Extension<SessionState>,
    Extension(config): Extension<Arc<AppConfig>>,
    Extension(imap_client): Extension<Arc<dyn ImapClient>>,
    Extension(search_engine): Extension<Arc<SearchEngine>>,
    Extension(db_pool_manager): Extension<Arc<db::pool::DbPoolManager>>,
    link_proxy: Option<Extension<Arc<crate::link_proxy::LinkProxySecret>>>,
    Path((folder_id, uid)): Path<(FolderId, u32)>,
) -> Result<Response, AppError> {
    let folder = cipher_for(&session).decrypt(&folder_id)?;
    let creds = build_creds(&session);

    // Check SQLite cache first. If it's usable, resolve fully here (sync-only,
    // no IMAP round-trip needed).
    enum CachedBodyOutcome {
        Ready(Box<BodyData>),
        NeedsFetch,
    }

    let outcome = {
        let folder = folder.clone();
        db::pool::with_user_db(&db_pool_manager, &session.user_hash, move |conn| {
            let cached_body = db::messages::get_cached_body(conn, &folder, uid)?;

            // Treat a cache hit with missing attachments_json as stale (pre-V006
            // cache). Re-fetch from IMAP so attachments and inline images are
            // properly resolved. The same for a cache the deep indexer wrote
            // before it shared `prepare_body_for_cache` (raw attachment data
            // instead of metadata, cid: images unresolved).
            // An OpenPGP/MIME message is fetched each time: its status (the
            // ciphertext, the signed bytes) is not in the cache, and without it
            // an encrypted message showed as an empty one.
            let usable_cache = cached_body.filter(|c| {
                c.attachments_json
                    .as_deref()
                    .is_some_and(|j| serde_json::from_str::<Vec<AttachmentMeta>>(j).is_ok())
                    && !c.raw_headers.as_deref().is_some_and(is_pgp_mime)
            });

            let Some(cached) = usable_cache else {
                return Ok(CachedBodyOutcome::NeedsFetch);
            };
            if let Err(e) = crate::body_cache::touch(conn, &folder, uid, crate::body_cache::now()) {
                tracing::debug!(error = %e, "Could not note the message as opened");
            }

            let attachments: Vec<AttachmentMeta> = cached
                .attachments_json
                .as_deref()
                .and_then(|j| serde_json::from_str(j).ok())
                .unwrap_or_default();
            let mut cached = cached;
            // Cached before V056: inline images are data: URIs in the HTML.
            // Convert once (this runs on a blocking thread, not the runtime).
            // If storing fails the message still shows, from the old HTML.
            if cached.inline_key.is_none() {
                let converted = cached.html.as_deref().and_then(|h| crate::inline_parts::convert_legacy(h, &attachments));
                let (new_html, parts) = converted.map_or((None, Vec::new()), |(h, p)| (Some(h), p));
                let key = crate::inline_parts::key_for(&parts);
                match db::inline_parts::convert_legacy_body(conn, &folder, uid, new_html.as_deref(), &key, &parts) {
                    Ok(()) => {
                        if new_html.is_some() {
                            cached.html = new_html;
                        }
                        cached.inline_key = Some(key);
                    }
                    Err(e) => tracing::warn!(error = %e, "Could not convert cached inline images"),
                }
            }
            let inline_key = cached.inline_key.clone().unwrap_or_default();
            let theme = cached.email_theme;
            let (email_theme, html, text) = if theme.is_none() && let Some(ref html) = cached.html {
                let detected = email_theme::detect_email_theme(html).map(|t| t.as_i32());
                if let Some(t) = detected {
                    let _ = db::messages::update_email_theme(conn, &folder, uid, t);
                }
                (detected, cached.html, cached.text)
            } else {
                (theme, cached.html, cached.text)
            };

            Ok(CachedBodyOutcome::Ready(Box::new(BodyData {
                body_html: html,
                body_text: text,
                attachments,
                raw_headers: cached.raw_headers.unwrap_or_default(),
                email_theme,
                pgp_status: None,
                inline_key,
            })))
        })
        .await
        .map_err(|e| AppError::InternalError(format!("Database error: {e}")))?
    };

    // A cached body was indexed when it was fetched (below, or by the sync's
    // deep-index phase), so only a freshly fetched one needs indexing.
    let fetched_body = matches!(outcome, CachedBodyOutcome::NeedsFetch);
    let BodyData { body_html, body_text, attachments, raw_headers, email_theme, pgp_status, inline_key } = match outcome {
        CachedBodyOutcome::Ready(data) => *data,
        CachedBodyOutcome::NeedsFetch => {
            // Fetch from IMAP.
            let body = imap_client
                .fetch_body(&creds, &folder, uid)
                .await
                .map_err(|e| match e {
                    crate::imap::client::ImapError::MessageNotFound { .. } => AppError::NotFound(format!("Message UID {uid} not found in folder {folder}")),
                    other => AppError::ServiceUnavailable(format!("IMAP error: {other}")),
                });

            let body = match body {
                Ok(b) => b,
                // IMAP out of reach: the message is still there. Bodies are
                // fetched on demand now (body cache policy), so this is no
                // reason to forget it.
                Err(app_err @ AppError::ServiceUnavailable(_)) => return Err(app_err),
                Err(app_err) => {
                    // Message exists in local DB but the server no longer has
                    // it (deleted server-side) — remove the stale cache entry,
                    // search index entry, and invalidate the folder so the
                    // list refreshes.
                    let folder2 = folder.clone();
                    let _ = db::pool::with_user_db(&db_pool_manager, &session.user_hash, move |conn| {
                        let _ = db::fetch_accounts::record_vanished(conn, &folder2, &[uid], crate::body_cache::now());
                        let _ = db::messages::delete_message(conn, &folder2, uid);
                        let _ = db::folders::invalidate_folder_freshness(conn, &folder2);
                        Ok::<(), String>(())
                    })
                    .await;
                    if let Ok(user_index) = search_engine.open_user_index(&session.user_hash) {
                        let folder3 = folder.clone();
                        let _ = tokio::task::spawn_blocking(move || user_index.delete_message(uid, &folder3)).await;
                    }
                    return Err(app_err);
                }
            };

            let PreparedBody { html: resolved_html, attachments: attachment_meta, attachments_json: att_json, email_theme: detected_theme, invite_uid, inline_key, inline_parts } =
                prepare_body_for_cache(&body);

            {
                let folder = folder.clone();
                let resolved_html = resolved_html.clone();
                let text_plain = body.text_plain.clone();
                let raw_headers = body.raw_headers.clone();
                let inline_key = inline_key.clone();
                db::pool::with_user_db(&db_pool_manager, &session.user_hash, move |conn| {
                    if let Some(ref ical) = invite_uid {
                        let _ = crate::calendar::invite::record_invite_message(conn, &folder, uid, ical);
                    }
                    db::messages::cache_message_body(conn, &folder, uid, CacheMessageBodyParams { html: resolved_html.as_deref(), text: text_plain.as_deref(), attachments_json: att_json.as_deref(), raw_headers: Some(&raw_headers), email_theme: detected_theme, inline_key: Some(&inline_key), inline_parts: &inline_parts, opened_at: Some(crate::body_cache::now()) })
                })
                .await
                .map_err(|e| AppError::InternalError(format!("Database error: {e}")))?;
            }

            BodyData {
                body_html: resolved_html,
                body_text: body.text_plain,
                attachments: attachment_meta,
                raw_headers: body.raw_headers,
                email_theme: detected_theme,
                pgp_status: body.pgp_status,
                inline_key,
            }
        }
    };

    // Get the message header from cache (use efficient single-message lookup).
    // If the header hasn't been synced yet (e.g. DB was cleared and sync is
    // still running), fall back to parsing the raw headers we already fetched.
    let (msg, thread_messages) = {
        let folder = folder.clone();
        let raw_headers_for_fallback = raw_headers.clone();
        let attachments_len = attachments.len();
        db::pool::with_user_db(&db_pool_manager, &session.user_hash, move |conn| {
            let msg = db::messages::get_single_message(conn, &folder, uid)?;
            let msg = match msg {
                Some(m) => m,
                None => build_synthetic_message(uid, &folder, &raw_headers_for_fallback, attachments_len),
            };
            let thread_messages = if let Some(ref message_id) = msg.message_id {
                db::messages::get_full_thread(conn, message_id, msg.references_header.as_deref()).unwrap_or_default()
            } else {
                vec![]
            };
            Ok((msg, thread_messages))
        })
        .await
        .map_err(|e| AppError::InternalError(format!("Database error: {e}")))?
    };

    // Re-index message with full body text for search, off the async
    // runtime: an index commit is blocking disk work, and the response
    // doesn't depend on it. Skip indexing for Spam/Junk/Trash folders.
    // Once the index has the body, the deep indexer can pass the message
    // (`indexed`), and the body cache may drop it later. Junk and trash are
    // not indexed: nothing to wait for there.
    if fetched_body {
        let excluded = crate::folder_kind::is_excluded(&session.user_hash, &folder);
        let text = crate::snippet::body_text(body_text.as_deref(), body_html.as_deref());
        let indexable = (!excluded).then(|| IndexableMessage {
            uid: msg.uid,
            folder: msg.folder.clone(),
            subject: msg.subject.clone(),
            from_address: msg.from_address.clone(),
            from_name: msg.from_name.clone(),
            to_addresses: msg.to_addresses.clone(),
            body_text: text,
            date_epoch: msg.date_epoch,
            has_attachments: msg.has_attachments,
            attachments: None,
        });
        let search_engine = Arc::clone(&search_engine);
        let db_pool_manager = Arc::clone(&db_pool_manager);
        let user_hash = session.user_hash.clone();
        let done = vec![(folder.clone(), uid)];
        tokio::spawn(async move {
            if let Some(indexable) = indexable {
                let uh = user_hash.clone();
                let indexed = tokio::task::spawn_blocking(move || {
                    search_engine.open_user_index(&uh).and_then(|ix| ix.index_message(&indexable))
                })
                .await;
                if !matches!(indexed, Ok(Ok(()))) {
                    return;
                }
            }
            let _ = db::pool::with_user_db(&db_pool_manager, &user_hash, move |conn| db::messages::mark_indexed(conn, &done)).await;
        });
    }

    let resp_cipher = cipher_for(&session);
    let thread: Vec<ThreadMessage> = thread_messages.into_iter().map(|m| thread_message(&resp_cipher, m)).collect();

    // If link proxy is enabled, rewrite all http(s) hrefs in the HTML body.
    // We do this at response time (not cache time) so toggling the feature
    // doesn't leave stale proxy or non-proxy links in the cache.
    // Skip rewriting for PGP-encrypted messages: there is no HTML to rewrite,
    // and the decrypted content must never pass through the proxy.
    use crate::imap::types::PgpStatusKind;
    let is_encrypted = pgp_status
        .as_ref()
        .is_some_and(|s| s.kind == PgpStatusKind::Encrypted);
    // Remote images go through the privacy image proxy (and tracking pixels are
    // dropped) when it is enabled; also done at response time, like links.
    // An invitation is answered with Rav's card above the message; Google's
    // own reply buttons in the mail only lead to Google, so leave them out.
    let is_invitation = attachments.iter().any(|a| {
        a.content_type.to_ascii_lowercase().starts_with("text/calendar")
            || a.filename.as_deref().is_some_and(|f| f.to_ascii_lowercase().ends_with(".ics"))
    });
    let body_html = if is_invitation { body_html.map(|h| crate::calendar::invite::strip_google_rsvp(&h)) } else { body_html };

    // cid: images point at the inline image route (named after the attachment).
    let body_html = body_html.map(|h| {
        let base = config.base_path.as_deref().unwrap_or("");
        crate::inline_parts::link_html(&h, &attachments, &inline_key, base, session.account_id.as_ref())
    });

    let body_html = match (body_html, crate::image_proxy::global()) {
        (Some(html), Some(proxy)) if !is_encrypted => {
            let base = config.base_path.as_deref().unwrap_or("");
            let rewritten = proxy.rewrite_html(&html, &session.user_hash, base);
            if rewritten.trackers_removed > 0 {
                tracing::debug!(uid = msg.uid, trackers = rewritten.trackers_removed, "Removed tracking pixels");
            }
            Some(rewritten.html)
        }
        (html, _) => html,
    };

    let body_html = match (body_html, link_proxy) {
        (Some(html), Some(Extension(secret))) if !is_encrypted => {
            let base = config.base_path.as_deref().unwrap_or("");
            // The whole body: cutting it at a size dropped the end of long mail.
            Some(crate::link_proxy::rewrite_html_links(&html, &secret.0, &session.user_hash, base))
        }
        (html, _) => html,
    };

    // The user's remote image setting for this sender. A failure blocks them
    // (the safe side); "Show images" still loads them.
    let remote_images = if crate::folder_kind::is_excluded(&session.user_hash, &msg.folder) {
        // Junk and deleted mail never loads images by itself, whatever the
        // setting: "Show images" still does.
        crate::remote_images::RemoteImages::Ask
    } else {
        let from = msg.from_address.clone();
        let proxy_on = crate::image_proxy::global().is_some();
        db::pool::with_user_db(&db_pool_manager, &session.user_hash, move |conn| crate::remote_images::decide(conn, &from, proxy_on))
            .await
            .unwrap_or(crate::remote_images::RemoteImages::Ask)
    };

    // Sender trust (DKIM/SPF/DMARC from a trusted server, look-alike
    // warnings). Worked out each time from the cached headers; a failure
    // leaves the mark out rather than failing the message.
    let sender_trust = {
        let admin_ids = crate::sender_trust::parse_id_list(&config.trusted_authserv_ids);
        let login = session.email.clone();
        let raw = raw_headers.clone();
        let (name, address, message_id, fetched_from, folder) =
            (msg.from_name.clone(), msg.from_address.clone(), msg.message_id.clone(), msg.fetched_from.clone(), msg.folder.clone());
        db::pool::with_user_db(&db_pool_manager, &session.user_hash, move |conn| {
            let facts = crate::sender_trust::MessageFacts {
                folder: &folder,
                raw_headers: &raw,
                from_name: &name,
                from_address: &address,
                message_id: message_id.as_deref(),
                fetched_from: fetched_from.as_deref(),
            };
            crate::sender_trust::for_message(conn, &admin_ids, &login, &facts)
        })
        .await
        .unwrap_or_else(|e| {
            tracing::debug!(error = %e, "Could not work out the sender trust");
            None
        })
    };

    // Not offered for junk or deleted mail: unsubscribing confirms the address.
    let unsubscribe = if crate::folder_kind::is_excluded(&session.user_hash, &msg.folder) {
        None
    } else {
        crate::unsubscribe::parse(&raw_headers)
    };

    Ok(Json(MessageDetailResponse {
        uid: msg.uid,
        folder_id: resp_cipher.encrypt(&msg.folder),
        folder_name: msg.folder.clone(),
        subject: msg.subject,
        from_address: msg.from_address,
        from_name: msg.from_name,
        to_addresses: parse_address_list(&msg.to_addresses),
        cc_addresses: parse_address_list(&msg.cc_addresses),
        date: msg.date,
        flags: parse_flags(&msg.flags),
        has_attachments: msg.has_attachments,
        html: body_html,
        text: body_text,
        raw_headers,
        unsubscribe,
        attachments,
        thread,
        email_theme: email_theme.map(|t| match t {
            0 => EmailTheme::Light,
            1 => EmailTheme::Dark,
            2 => EmailTheme::Transparent,
            3 => EmailTheme::Adaptive,
            _ => EmailTheme::Light,
        }),
        pgp_status,
        remote_images: Some(remote_images),
        fetched_from: msg.fetched_from,
        sender_trust,
    })
    .into_response())
}

/// `PATCH /api/messages/:folder/:uid/flags`
///
/// Updates message flags on the IMAP server and in the SQLite cache.
pub async fn update_flags(
    Extension(session): Extension<SessionState>,
    Extension(imap_client): Extension<Arc<dyn ImapClient>>,
    Extension(db_pool_manager): Extension<Arc<db::pool::DbPoolManager>>,
    Path((folder_id, uid)): Path<(FolderId, u32)>,
    Json(body): Json<UpdateFlagsRequest>,
) -> Result<Response, AppError> {
    let folder = cipher_for(&session).decrypt(&folder_id)?;
    validate_flags(&body.flags)?;

    let creds = build_creds(&session);

    // Convert flags to &str slices for the IMAP client.
    let flag_refs: Vec<&str> = body.flags.iter().map(|s| s.as_str()).collect();

    if body.add {
        imap_client
            .add_flags(&creds, &folder, uid, &flag_refs)
            .await
            .map_err(|e| AppError::ServiceUnavailable(format!("IMAP error: {e}")))?;
    } else {
        imap_client
            .remove_flags(&creds, &folder, uid, &flag_refs)
            .await
            .map_err(|e| AppError::ServiceUnavailable(format!("IMAP error: {e}")))?;
    }

    // Update SQLite cache: read current flags, add/remove, write back.
    db::pool::with_user_db(&db_pool_manager, &session.user_hash, move |conn| {
        let current_flags_csv: String = conn
            .query_row(
                "SELECT flags FROM messages WHERE folder = ?1 AND uid = ?2",
                rusqlite::params![&folder, uid],
                |row| row.get(0),
            )
            .unwrap_or_default();

        let mut current_flags: Vec<String> = if current_flags_csv.is_empty() {
            vec![]
        } else {
            current_flags_csv.split(',').map(|s| s.to_string()).collect()
        };

        if body.add {
            for flag in &body.flags {
                if !current_flags.contains(flag) {
                    current_flags.push(flag.clone());
                }
            }
        } else {
            current_flags.retain(|f| !body.flags.contains(f));
        }

        let new_flags_csv = current_flags.join(",");
        db::messages::update_message_flags(conn, &folder, uid, &new_flags_csv)?;

        // Refresh unread count after flag change.
        db::folders::refresh_unread_count(conn, &folder)?;

        Ok(())
    })
    .await
    .map_err(|e| AppError::InternalError(format!("Database error: {e}")))?;

    Ok(Json(serde_json::json!({ "status": "ok" })).into_response())
}

/// `PATCH /api/messages/:folder/flags/bulk`
///
/// Updates flags on multiple messages in one IMAP command and one DB
/// transaction, instead of one request per message.
pub async fn bulk_update_flags(
    Extension(session): Extension<SessionState>,
    Extension(imap_client): Extension<Arc<dyn ImapClient>>,
    Extension(db_pool_manager): Extension<Arc<db::pool::DbPoolManager>>,
    Path(folder_id): Path<FolderId>,
    Json(body): Json<BulkUpdateFlagsRequest>,
) -> Result<Response, AppError> {
    let folder = cipher_for(&session).decrypt(&folder_id)?;
    validate_flags(&body.flags)?;

    if body.uids.is_empty() {
        return Ok(Json(BulkMessageOpResponse { failed_uids: vec![], filter_suggestion: None }).into_response());
    }

    let creds = build_creds(&session);
    let flag_refs: Vec<&str> = body.flags.iter().map(|s| s.as_str()).collect();

    // IMAP UID commands silently skip UIDs that don't exist in the mailbox,
    // so it's safe to send the full (possibly-bogus) UID set in one command.
    if body.add {
        imap_client
            .add_flags_bulk(&creds, &folder, &body.uids, &flag_refs)
            .await
            .map_err(|e| AppError::ServiceUnavailable(format!("IMAP error: {e}")))?;
    } else {
        imap_client
            .remove_flags_bulk(&creds, &folder, &body.uids, &flag_refs)
            .await
            .map_err(|e| AppError::ServiceUnavailable(format!("IMAP error: {e}")))?;
    }

    let uids = body.uids.clone();
    let add = body.add;
    let flags = body.flags.clone();
    let failed_uids = db::pool::with_user_db(&db_pool_manager, &session.user_hash, move |conn| {
        let tx = crate::db::write_tx(conn).map_err(|e| format!("Transaction error: {e}"))?;

        let found = db::messages::filter_existing_uids(&tx, &folder, &uids)?;
        let mut failed_uids: Vec<u32> = uids.iter().copied().filter(|u| !found.contains(u)).collect();
        failed_uids.sort_unstable();

        for uid in uids.iter().filter(|u| found.contains(u)) {
            let current_flags_csv: String = tx
                .query_row(
                    "SELECT flags FROM messages WHERE folder = ?1 AND uid = ?2",
                    rusqlite::params![&folder, uid],
                    |row| row.get(0),
                )
                .unwrap_or_default();

            let mut current_flags: Vec<String> = if current_flags_csv.is_empty() {
                vec![]
            } else {
                current_flags_csv.split(',').map(|s| s.to_string()).collect()
            };

            if add {
                for flag in &flags {
                    if !current_flags.contains(flag) {
                        current_flags.push(flag.clone());
                    }
                }
            } else {
                current_flags.retain(|f| !flags.contains(f));
            }

            let new_flags_csv = current_flags.join(",");
            db::messages::update_message_flags(&tx, &folder, *uid, &new_flags_csv)?;
        }

        db::folders::refresh_unread_count(&tx, &folder)?;

        tx.commit()
            .map_err(|e| format!("Transaction commit error: {e}"))?;
        Ok(failed_uids)
    })
    .await
    .map_err(|e| AppError::InternalError(format!("Database error: {e}")))?;

    Ok(Json(BulkMessageOpResponse { failed_uids, filter_suggestion: None }).into_response())
}

/// Remove messages that were moved or deleted from the search index.
///
/// Their cache rows are gone, so search already drops these hits, but nothing
/// else would ever remove them: they would stay in the index for good and
/// take up places in the ranked results that real matches should get. The
/// destination copy of a moved message is indexed when that folder syncs.
///
/// Best-effort: the IMAP change already succeeded, so a failure here is only
/// logged.
pub(crate) async fn remove_from_search_index(
    search_engine: &Arc<SearchEngine>,
    user_hash: &str,
    folder: &str,
    uids: Vec<u32>,
) {
    if uids.is_empty() || crate::folder_kind::is_excluded(user_hash, folder) {
        return;
    }
    let search_engine = Arc::clone(search_engine);
    let user_hash = user_hash.to_string();
    let folder = folder.to_string();
    let result = tokio::task::spawn_blocking(move || {
        search_engine.open_user_index(&user_hash)?.delete_messages(&folder, &uids)
    })
    .await;
    if !matches!(result, Ok(Ok(()))) {
        tracing::warn!(?result, "Failed to remove messages from search index");
    }
}

/// `POST /api/messages/move`
///
/// Moves a message from one folder to another on the IMAP server and
/// removes it from the source folder in SQLite cache and search index.
pub async fn move_message_handler(
    Extension(session): Extension<SessionState>,
    Extension(config): Extension<Arc<AppConfig>>,
    Extension(imap_client): Extension<Arc<dyn ImapClient>>,
    Extension(db_pool_manager): Extension<Arc<db::pool::DbPoolManager>>,
    Extension(search_engine): Extension<Arc<SearchEngine>>,
    Json(body): Json<MoveMessageRequest>,
) -> Result<Response, AppError> {
    let cipher = cipher_for(&session);
    let from_folder = cipher.decrypt(&body.from_folder)?;
    let to_folder = cipher.decrypt(&body.to_folder)?;
    let creds = build_creds(&session);

    // Filed by hand: counted for filter suggestions (#89), read before the
    // move drops the row.
    let senders = if from_folder == to_folder {
        Vec::new()
    } else {
        crate::routes::filter_suggestions::senders_of(&session, &db_pool_manager, vec![(body.uid, from_folder.clone())], None).await
    };

    // The client needs the message's new UID in the destination to undo the
    // move. Servers without UIDPLUS do not report it: then the Message-ID
    // finds the message again.
    let message_id = db::pool::with_user_db(&db_pool_manager, &session.user_hash, {
        let from_folder = from_folder.clone();
        let uid = body.uid;
        move |conn| Ok(db::messages::get_single_message(conn, &from_folder, uid)?.and_then(|m| m.message_id))
    })
    .await
    .ok()
    .flatten();

    // Move on IMAP server. A UIDPLUS server says where the message went
    // (COPYUID); otherwise it is looked up by Message-ID.
    let copied_uid = imap_client
        .move_message(&creds, &from_folder, body.uid, &to_folder)
        .await
        .map_err(|e| AppError::ServiceUnavailable(format!("IMAP error: {e}")))?;

    let new_uid = match (copied_uid, message_id.as_deref().filter(|m| !m.is_empty())) {
        (Some(uid), _) => Some(uid),
        (None, Some(mid)) => imap_client.find_uid_by_message_id(&creds, &to_folder, mid).await.ok().flatten(),
        (None, None) => None,
    };

    remove_from_search_index(&search_engine, &session.user_hash, &from_folder, vec![body.uid]).await;

    let user = session.user_hash.clone();
    let filed_into = to_folder.clone();
    let stats = db_pool_manager.stats().clone();
    db::pool::with_user_db(&db_pool_manager, &session.user_hash, move |conn| {
        // Moved into the inbox by hand: a muted conversation leaves it there.
        crate::mute::note_move(conn, &user, &from_folder, &[body.uid], &to_folder);
        stats.removed(conn, &user, &from_folder, Some(&to_folder), 1);

        // Check if the message was unread before removing it from the source
        // cache, so we can adjust the destination folder's unread count.
        let was_unread = db::messages::get_single_message(conn, &from_folder, body.uid)?
            .map(|m| !m.flags.contains("\\Seen"))
            .unwrap_or(false);

        // Moved out of the Snoozed folder by hand: no longer snoozed.
        db::snooze::cancel_for_uids(conn, &from_folder, &[body.uid])?;

        // Delete from source folder cache. We don't keep the row in the
        // destination because the UID changes after an IMAP MOVE, and a
        // stale UID would cause 404s when trying to fetch the message body.
        db::messages::delete_message(conn, &from_folder, body.uid)?;

        // Refresh source folder unread count (now accurate since the row is gone).
        db::folders::refresh_unread_count(conn, &from_folder)?;

        // Bump destination folder unread count if the moved message was unread.
        if was_unread {
            db::folders::adjust_unread_count(conn, &to_folder, 1)?;
        }

        // Invalidate destination folder cache so the next list request forces
        // an IMAP resync and picks up the moved message with its new UID.
        db::folders::invalidate_folder_freshness(conn, &to_folder)?;

        Ok(())
    })
    .await
    .map_err(|e| AppError::InternalError(format!("Database error: {e}")))?;

    let suggestion = crate::routes::filter_suggestions::after_user_action(
        &session,
        &config,
        &db_pool_manager,
        senders,
        crate::filter_suggest::Kind::Folder,
        filed_into,
    )
    .await;
    let mut answer = serde_json::json!({ "status": "ok", "new_uid": new_uid });
    if let Some(s) = suggestion {
        answer["filter_suggestion"] = serde_json::to_value(s).unwrap_or_default();
    }
    Ok(Json(answer).into_response())
}

/// `POST /api/messages/move/bulk`
///
/// Moves multiple messages from one folder to another in one IMAP command
/// and one DB transaction, instead of one request per message.
pub async fn bulk_move_messages(
    Extension(session): Extension<SessionState>,
    Extension(config): Extension<Arc<AppConfig>>,
    Extension(imap_client): Extension<Arc<dyn ImapClient>>,
    Extension(db_pool_manager): Extension<Arc<db::pool::DbPoolManager>>,
    Extension(search_engine): Extension<Arc<SearchEngine>>,
    Json(body): Json<BulkMoveMessagesRequest>,
) -> Result<Response, AppError> {
    let cipher = cipher_for(&session);
    let from_folder = cipher.decrypt(&body.from_folder)?;
    let to_folder = cipher.decrypt(&body.to_folder)?;

    if body.uids.is_empty() {
        return Ok(Json(BulkMessageOpResponse { failed_uids: vec![], filter_suggestion: None }).into_response());
    }

    let creds = build_creds(&session);

    // Filed by hand: counted for filter suggestions (#89), read before the
    // move drops the rows.
    let senders = if from_folder == to_folder {
        Vec::new()
    } else {
        let messages = body.uids.iter().map(|uid| (*uid, from_folder.clone())).collect();
        crate::routes::filter_suggestions::senders_of(&session, &db_pool_manager, messages, None).await
    };
    let filed_into = to_folder.clone();

    // Move on IMAP server. IMAP UID commands silently skip UIDs that don't
    // exist in the mailbox, so it's safe to send the full (possibly-bogus)
    // UID set in one command.
    let pairs = imap_client
        .move_message_bulk(&creds, &from_folder, &body.uids, &to_folder)
        .await
        .map_err(|e| AppError::ServiceUnavailable(format!("IMAP error: {e}")))?;
    // What the server moved, when it says (UIDPLUS COPYUID): a UID the cache
    // still had but the server did not is gone already; its stale row is
    // dropped below and it is reported as not found, not as moved.
    let moved: Option<std::collections::HashSet<u32>> =
        (!pairs.is_empty()).then(|| pairs.iter().map(|(uid, _)| *uid).collect());

    remove_from_search_index(&search_engine, &session.user_hash, &from_folder, body.uids.clone()).await;

    let uids = body.uids.clone();
    let user = session.user_hash.clone();
    let stats = db_pool_manager.stats().clone();
    let failed_uids = db::pool::with_user_db(&db_pool_manager, &session.user_hash, move |conn| {
        // Moved into the inbox by hand: a muted conversation leaves it there.
        crate::mute::note_move(conn, &user, &from_folder, &uids, &to_folder);
        let tx = crate::db::write_tx(conn).map_err(|e| format!("Transaction error: {e}"))?;

        let found = db::messages::filter_existing_uids(&tx, &from_folder, &uids)?;
        let was_moved = |u: &u32| moved.as_ref().is_none_or(|m| m.contains(u));
        let mut failed_uids: Vec<u32> = uids.iter().copied().filter(|u| !found.contains(u) || !was_moved(u)).collect();
        let moved_count = found.iter().filter(|u| was_moved(u)).count() as u64;
        stats.removed(&tx, &user, &from_folder, Some(&to_folder), moved_count);
        failed_uids.sort_unstable();
        failed_uids.dedup();

        // Moved out of the Snoozed folder by hand: no longer snoozed.
        db::snooze::cancel_for_uids(&tx, &from_folder, &uids)?;

        let mut unread_moved = 0i32;
        for uid in uids.iter().filter(|u| found.contains(u)) {
            let was_unread = db::messages::get_single_message(&tx, &from_folder, *uid)?
                .map(|m| !m.flags.contains("\\Seen"))
                .unwrap_or(false);
            if was_unread && was_moved(uid) {
                unread_moved += 1;
            }

            // Delete from source folder cache. We don't keep the row in the
            // destination because the UID changes after an IMAP MOVE, and a
            // stale UID would cause 404s when trying to fetch the message body.
            db::messages::delete_message(&tx, &from_folder, *uid)?;
        }

        // Refresh source folder unread count (now accurate since the rows are gone).
        db::folders::refresh_unread_count(&tx, &from_folder)?;

        // Bump destination folder unread count by however many moved messages were unread.
        if unread_moved > 0 {
            db::folders::adjust_unread_count(&tx, &to_folder, unread_moved)?;
        }

        // Invalidate destination folder cache so the next list request forces
        // an IMAP resync and picks up the moved messages with their new UIDs.
        db::folders::invalidate_folder_freshness(&tx, &to_folder)?;

        tx.commit()
            .map_err(|e| format!("Transaction commit error: {e}"))?;
        Ok(failed_uids)
    })
    .await
    .map_err(|e| AppError::InternalError(format!("Database error: {e}")))?;

    let filter_suggestion = crate::routes::filter_suggestions::after_user_action(
        &session,
        &config,
        &db_pool_manager,
        senders,
        crate::filter_suggest::Kind::Folder,
        filed_into,
    )
    .await;
    Ok(Json(BulkMessageOpResponse { failed_uids, filter_suggestion }).into_response())
}

/// A fetched body in the form it is cached in: the HTML with its cid:
/// references, the inline parts they point at (stored apart, see
/// `crate::inline_parts`), attachment metadata (not data), and the detected
/// email theme.
pub(crate) struct PreparedBody {
    pub(crate) html: Option<String>,
    pub(crate) attachments: Vec<AttachmentMeta>,
    pub(crate) attachments_json: Option<String>,
    pub(crate) email_theme: Option<i32>,
    /// UID of the meeting invitation the message carries, if any.
    pub(crate) invite_uid: Option<String>,
    /// Key of `inline_parts` (`""` when there are none).
    pub(crate) inline_key: String,
    pub(crate) inline_parts: Vec<db::inline_parts::InlinePart>,
}

/// Prepare a fetched body for the cache and the client. Used both when a message
/// is opened and by the sync's deep indexer, so both cache the same thing.
pub(crate) fn prepare_body_for_cache(body: &crate::imap::client::ImapMessageBody) -> PreparedBody {
    let cids = body.text_html.as_deref().map(crate::inline_parts::referenced_cids).unwrap_or_default();
    let attachments: Vec<AttachmentMeta> = body
        .attachments
        .iter()
        .enumerate()
        .map(|(i, a)| AttachmentMeta {
            id: i.to_string(),
            filename: a.filename.clone(),
            content_type: attachment_content_type(&a.content_type, a.filename.as_deref(), &a.data),
            size: a.size,
            content_id: a.content_id.clone(),
            inline: a.content_id.as_deref().is_some_and(|cid| cids.contains(cid)),
        })
        .collect();

    // The parts the HTML shows inline. The HTML keeps its cid: references; the
    // message response points them at the inline image route.
    let inline_parts: Vec<db::inline_parts::InlinePart> = body
        .attachments
        .iter()
        .zip(&attachments)
        .filter(|(_, meta)| meta.inline)
        .map(|(a, meta)| db::inline_parts::InlinePart {
            part: meta.id.parse().unwrap_or_default(),
            content_id: a.content_id.clone().unwrap_or_default(),
            content_type: a.content_type.split(';').next().unwrap_or("").trim().to_ascii_lowercase(),
            filename: a.filename.clone(),
            data: a.data.clone(),
        })
        .collect();
    let inline_key = crate::inline_parts::key_for(&inline_parts);

    let html = body.text_html.clone();
    let attachments_json = serde_json::to_string(&attachments).ok();
    let email_theme = html
        .as_ref()
        .and_then(|h| email_theme::detect_email_theme(h))
        .map(|t| t.as_i32());

    let invite_uid = crate::calendar::invite::invite_uid(body);
    PreparedBody { html, attachments, attachments_json, email_theme, invite_uid, inline_key, inline_parts }
}

/// The media type to present an attachment as.
///
/// Some mail programs send PDFs as `application/octet-stream`, or spell the
/// type in another case; those are reported as `application/pdf` so they can
/// be previewed. The filename alone is not trusted: the data must start with
/// the PDF signature.
pub(crate) fn attachment_content_type(content_type: &str, filename: Option<&str>, data: &[u8]) -> String {
    let is_pdf = content_type.eq_ignore_ascii_case("application/pdf")
        || (content_type.eq_ignore_ascii_case("application/octet-stream")
            && filename.is_some_and(|name| name.to_ascii_lowercase().ends_with(".pdf"))
            && data.starts_with(b"%PDF-"));
    if is_pdf { "application/pdf".to_string() } else { content_type.to_string() }
}

/// Attachment `attachment_id` (its index) of a message of the session's
/// account, fetched from IMAP: 400 for a bad index, 404 when the message or
/// the attachment is not there.
pub(crate) async fn fetch_attachment(
    session: &SessionState,
    imap_client: &Arc<dyn ImapClient>,
    folder_id: &FolderId,
    uid: u32,
    attachment_id: &str,
) -> Result<(usize, crate::imap::client::ImapAttachment), AppError> {
    let folder = cipher_for(session).decrypt(folder_id)?;
    let creds = build_creds(session);

    // Parse the attachment index.
    let index: usize = attachment_id
        .parse()
        .map_err(|_| AppError::BadRequest(format!("Invalid attachment id: {attachment_id}")))?;

    // Fetch the full message body from IMAP.
    let body = imap_client
        .fetch_body(&creds, &folder, uid)
        .await
        .map_err(|e| match e {
            crate::imap::client::ImapError::MessageNotFound { .. } => {
                AppError::NotFound(format!("Message UID {uid} not found in folder {folder}"))
            }
            other => AppError::ServiceUnavailable(format!("IMAP error: {other}")),
        })?;

    // Find the attachment by index.
    let attachment = body
        .attachments
        .into_iter()
        .nth(index)
        .ok_or_else(|| {
            AppError::NotFound(format!(
                "Attachment {attachment_id} not found on message UID {uid}"
            ))
        })?;

    Ok((index, attachment))
}

/// `GET /api/messages/:folder/:uid/attachments/:attachment_id`
///
/// Downloads an attachment by its index from the message.
pub async fn download_attachment(
    Extension(session): Extension<SessionState>,
    Extension(imap_client): Extension<Arc<dyn ImapClient>>,
    Path((folder_id, uid, attachment_id)): Path<(FolderId, u32, String)>,
) -> Result<Response, AppError> {
    let (index, attachment) = fetch_attachment(&session, &imap_client, &folder_id, uid, &attachment_id).await?;

    // Build the response with appropriate headers.
    let raw_filename = attachment
        .filename
        .unwrap_or_else(|| format!("attachment_{index}"));
    // Strip ASCII control characters (U+0000-U+001F and U+007F). MIME
    // decoders can surface them via quoted-pair escapes in malformed emails,
    // and HeaderValue rejects those bytes. HeaderValue::from_str routes
    // through is_valid (accepts 0x09, 0x20-0x7E, 0x80-0xFF; rejects
    // 0x00-0x08, 0x0A-0x1F, 0x7F), so non-ASCII UTF-8 bytes are fine.
    let filename: String = raw_filename
        .chars()
        .filter(|c| !c.is_ascii_control())
        .collect();
    // Fall back to a safe default if stripping left nothing (e.g. the
    // original filename was composed entirely of control characters).
    let filename = if filename.is_empty() {
        format!("attachment_{index}")
    } else {
        filename
    };
    let content_type = attachment_content_type(&attachment.content_type, Some(&filename), &attachment.data);

    // The sender's file and type: inline only for plain images, PDF and
    // text, always nosniff and sandboxed (an SVG or HTML file opened in a tab
    // of its own must not run script with this origin).
    Ok(crate::routes::untrusted::file_response(attachment.data, &content_type, &filename))
}

/// `DELETE /api/messages/:folder/:uid`
///
/// Permanently removes a message from the IMAP server, SQLite cache and
/// search index.
pub async fn delete_message_handler(
    Extension(session): Extension<SessionState>,
    Extension(imap_client): Extension<Arc<dyn ImapClient>>,
    Extension(db_pool_manager): Extension<Arc<db::pool::DbPoolManager>>,
    Extension(search_engine): Extension<Arc<SearchEngine>>,
    Path((folder_id, uid)): Path<(FolderId, u32)>,
) -> Result<Response, AppError> {
    let folder = cipher_for(&session).decrypt(&folder_id)?;
    let creds = build_creds(&session);

    // Expunge on IMAP server.
    imap_client
        .expunge_message(&creds, &folder, uid)
        .await
        .map_err(|e| AppError::ServiceUnavailable(format!("IMAP error: {e}")))?;

    remove_from_search_index(&search_engine, &session.user_hash, &folder, vec![uid]).await;

    // Delete from SQLite cache, noting the deletion of fetched mail (for
    // cleanup at the other account, see `fetch::cleanup`).
    let (stats, user) = (db_pool_manager.stats().clone(), session.user_hash.clone());
    db::pool::with_user_db(&db_pool_manager, &session.user_hash, move |conn| {
        stats.removed(conn, &user, &folder, None, 1);
        db::snooze::cancel_for_uids(conn, &folder, &[uid])?;
        db::fetch_accounts::record_deleted(conn, &folder, Some(&[uid]), db::fetch_accounts::origin::USER, crate::body_cache::now())?;
        db::messages::delete_message(conn, &folder, uid)?;
        // Refresh unread count for folder.
        db::folders::refresh_unread_count(conn, &folder)?;
        Ok(())
    })
    .await
    .map_err(|e| AppError::InternalError(format!("Database error: {e}")))?;

    Ok(Json(serde_json::json!({ "status": "ok" })).into_response())
}

/// `POST /api/messages/:folder/delete/bulk`
///
/// Permanently removes multiple messages from the IMAP server and SQLite
/// cache in one IMAP command and one DB transaction, instead of one request
/// per message.
pub async fn bulk_delete_messages(
    Extension(session): Extension<SessionState>,
    Extension(imap_client): Extension<Arc<dyn ImapClient>>,
    Extension(db_pool_manager): Extension<Arc<db::pool::DbPoolManager>>,
    Extension(search_engine): Extension<Arc<SearchEngine>>,
    Path(folder_id): Path<FolderId>,
    Json(body): Json<BulkDeleteMessagesRequest>,
) -> Result<Response, AppError> {
    let folder = cipher_for(&session).decrypt(&folder_id)?;

    if body.uids.is_empty() {
        return Ok(Json(BulkMessageOpResponse { failed_uids: vec![], filter_suggestion: None }).into_response());
    }

    let creds = build_creds(&session);

    // Expunge on IMAP server. IMAP UID commands silently skip UIDs that
    // don't exist in the mailbox, so it's safe to send the full
    // (possibly-bogus) UID set in one command.
    imap_client
        .expunge_message_bulk(&creds, &folder, &body.uids)
        .await
        .map_err(|e| AppError::ServiceUnavailable(format!("IMAP error: {e}")))?;

    remove_from_search_index(&search_engine, &session.user_hash, &folder, body.uids.clone()).await;

    let uids = body.uids.clone();
    let (stats, user) = (db_pool_manager.stats().clone(), session.user_hash.clone());
    let failed_uids = db::pool::with_user_db(&db_pool_manager, &session.user_hash, move |conn| {
        let tx = crate::db::write_tx(conn).map_err(|e| format!("Transaction error: {e}"))?;

        let found = db::messages::filter_existing_uids(&tx, &folder, &uids)?;
        stats.removed(&tx, &user, &folder, None, found.len() as u64);
        let mut failed_uids: Vec<u32> = uids.iter().copied().filter(|u| !found.contains(u)).collect();
        failed_uids.sort_unstable();

        db::snooze::cancel_for_uids(&tx, &folder, &uids)?;
        let deleted: Vec<u32> = uids.iter().copied().filter(|u| found.contains(u)).collect();
        db::fetch_accounts::record_deleted(&tx, &folder, Some(&deleted), db::fetch_accounts::origin::USER, crate::body_cache::now())?;
        for uid in &deleted {
            db::messages::delete_message(&tx, &folder, *uid)?;
        }
        db::folders::refresh_unread_count(&tx, &folder)?;

        tx.commit()
            .map_err(|e| format!("Transaction commit error: {e}"))?;
        Ok(failed_uids)
    })
    .await
    .map_err(|e| AppError::InternalError(format!("Database error: {e}")))?;

    Ok(Json(BulkMessageOpResponse { failed_uids, filter_suggestion: None }).into_response())
}

/// `POST /api/folders/{folder}/empty`
///
/// Deletes every message of the trash or the spam folder for good (only
/// those: anything else is refused), on the server and in the cache. Mail
/// arriving meanwhile (a higher UID) stays. Like deleting for good one by one,
/// fetched mail among it is noted for cleanup at the other account. Returns
/// how many messages the server had.
pub async fn empty_folder(
    Extension(session): Extension<SessionState>,
    Extension(imap_client): Extension<Arc<dyn ImapClient>>,
    Extension(db_pool_manager): Extension<Arc<db::pool::DbPoolManager>>,
    Path(folder_id): Path<FolderId>,
) -> Result<Response, AppError> {
    let folder = cipher_for(&session).decrypt(&folder_id)?;
    // Only the trash or spam folder: by its special-use flag, or by its whole
    // name when no folder has that flag (as the web app decides).
    let folders: Vec<(String, String)> = db::pool::with_user_db(&db_pool_manager, &session.user_hash, |conn| {
        let mut stmt = conn.prepare("SELECT name, flags FROM folders").map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))
            .map_err(|e| e.to_string())?;
        rows.collect::<Result<Vec<_>, _>>().map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| AppError::InternalError(format!("Database error: {e}")))?;
    if crate::folder_kind::emptiable(&folder, &folders).is_none() {
        return Err(AppError::BadRequest("Only the trash and the spam folder can be emptied".into()));
    }
    let creds = build_creds(&session);
    let uids = imap_client
        .fetch_uids_and_flags(&creds, &folder)
        .await
        .map_err(|e| AppError::ServiceUnavailable(format!("IMAP error: {e}")))?;
    let deleted = uids.len();
    let last = uids.iter().map(|(uid, _)| *uid).max();
    // Every UID up to the last one listed, as the range `1:last`: a short
    // command however fragmented the folder is, and mail arriving meanwhile
    // (a higher UID) stays.
    if let Some(last) = last {
        imap_client
            .expunge_through(&creds, &folder, last)
            .await
            .map_err(|e| AppError::ServiceUnavailable(format!("IMAP error: {e}")))?;
    }
    // Trash and spam are not in the search index; the cache up to the last
    // UID listed goes (also rows the server no longer had).
    db::pool::with_user_db(&db_pool_manager, &session.user_hash, move |conn| {
        let tx = crate::db::write_tx(conn).map_err(|e| format!("Transaction error: {e}"))?;
        let cached: Vec<u32> = db::messages::get_all_uids_and_flags(&tx, &folder)?
            .into_iter()
            .map(|(uid, _)| uid)
            .filter(|uid| last.is_none_or(|last| *uid <= last))
            .collect();
        db::snooze::cancel_for_uids(&tx, &folder, &cached)?;
        db::fetch_accounts::record_deleted(&tx, &folder, Some(&cached), db::fetch_accounts::origin::USER, crate::body_cache::now())?;
        for uid in &cached {
            db::messages::delete_message(&tx, &folder, *uid)?;
        }
        db::folders::refresh_unread_count(&tx, &folder)?;
        tx.commit().map_err(|e| format!("Transaction commit error: {e}"))
    })
    .await
    .map_err(|e| AppError::InternalError(format!("Database error: {e}")))?;
    Ok(Json(serde_json::json!({ "deleted": deleted })).into_response())
}

/// `POST /api/folders/{folder}/mark-all-read`
///
/// Marks every message in the folder as read via IMAP UID STORE 1:* +FLAGS (\Seen),
/// then updates the SQLite cache and refreshes the unread count.
pub async fn mark_all_read(
    Extension(session): Extension<SessionState>,
    Extension(imap_client): Extension<Arc<dyn ImapClient>>,
    Extension(db_pool_manager): Extension<Arc<db::pool::DbPoolManager>>,
    Path(folder_id): Path<FolderId>,
) -> Result<Response, AppError> {
    let folder = cipher_for(&session).decrypt(&folder_id)?;
    let creds = build_creds(&session);

    imap_client
        .mark_all_read(&creds, &folder)
        .await
        .map_err(|e| AppError::ServiceUnavailable(format!("IMAP error: {e}")))?;

    db::pool::with_user_db(&db_pool_manager, &session.user_hash, move |conn| mark_cached_folder_read(conn, &folder))
        .await
        .map_err(|e| AppError::InternalError(format!("Database error: {e}")))?;

    Ok(Json(serde_json::json!({ "status": "ok" })).into_response())
}

/// The cache after a folder was marked read on the server: every row seen,
/// and the folder's unread count recounted.
fn mark_cached_folder_read(conn: &rusqlite::Connection, folder: &str) -> Result<(), String> {
    conn.execute(
        "UPDATE messages SET flags = CASE WHEN flags = '' THEN '\\Seen' ELSE flags || ',\\Seen' END WHERE folder = ?1 AND flags NOT LIKE '%\\Seen%'",
        rusqlite::params![folder],
    ).map_err(|e| format!("Database error: {e}"))?;
    db::folders::refresh_unread_count(conn, folder)
}

/// `POST /api/folders/mark-all-read` → `{folders, marked, failed}`
///
/// Marks read every folder the unread badge counts (`crate::unread_badge`:
/// subscribed, not spam, trash, drafts or sent) that has unread mail in the
/// cache, one folder after another, as the per-folder route does. `folders`
/// is how many were marked, `marked` how many unread messages they had,
/// `failed` how many the server refused (the others are marked all the
/// same; all refused is an error).
pub async fn mark_all_folders_read(
    Extension(session): Extension<SessionState>,
    Extension(imap_client): Extension<Arc<dyn ImapClient>>,
    Extension(db_pool_manager): Extension<Arc<db::pool::DbPoolManager>>,
) -> Result<Response, AppError> {
    let creds = build_creds(&session);
    let folders: Vec<(String, u32)> = db::pool::with_user_db(&db_pool_manager, &session.user_hash, |conn| {
        db::folders::refresh_unread_counts(conn)?;
        Ok(db::folders::get_all_folders(conn)?
            .into_iter()
            .filter(|f| f.unread_count > 0 && crate::unread_badge::counts(f))
            .map(|f| (f.name, f.unread_count))
            .collect())
    })
    .await
    .map_err(|e| AppError::InternalError(format!("Database error: {e}")))?;

    let (mut done, mut marked, mut failed) = (0u32, 0u32, 0u32);
    for (folder, unread) in folders {
        if let Err(e) = imap_client.mark_all_read(&creds, &folder).await {
            tracing::warn!(error = %e, "Mark all read: the server refused a folder");
            failed += 1;
            continue;
        }
        db::pool::with_user_db(&db_pool_manager, &session.user_hash, move |conn| mark_cached_folder_read(conn, &folder))
            .await
            .map_err(|e| AppError::InternalError(format!("Database error: {e}")))?;
        done += 1;
        marked += unread;
    }
    if failed > 0 && done == 0 {
        return Err(AppError::ServiceUnavailable("IMAP error: could not mark the folders read".to_string()));
    }
    Ok(Json(serde_json::json!({ "folders": done, "marked": marked, "failed": failed })).into_response())
}

/// Request body for `POST /api/folders/oldest-unread`.
#[derive(serde::Deserialize, Default)]
pub struct OldestUnreadBody {
    /// The message open now (plaintext folder name and uid): skipped, as it
    /// may still be unread only because the read delay has not run out.
    #[serde(default)]
    pub skip: Option<OldestUnreadSkip>,
    /// Messages opened by the taps before (still unread when the read delay
    /// is long or off), so repeated taps go on instead of back. At most
    /// [`MAX_SKIPS`] are used.
    #[serde(default)]
    pub skips: Vec<OldestUnreadSkip>,
}

const MAX_SKIPS: usize = 100;

#[derive(serde::Deserialize)]
pub struct OldestUnreadSkip {
    pub folder: String,
    pub uid: u32,
}

/// `POST /api/folders/oldest-unread` → `{folder, uid}` or `null`
///
/// The oldest unread message (by date) in the folders the Mail icon counts
/// (`crate::unread_badge`): what tapping the icon opens, so repeated taps
/// work through the unread mail oldest first.
pub async fn oldest_unread(
    Extension(session): Extension<SessionState>,
    Extension(db_pool_manager): Extension<Arc<db::pool::DbPoolManager>>,
    body: Option<Json<OldestUnreadBody>>,
) -> Result<Response, AppError> {
    let b = body.map(|Json(b)| b).unwrap_or_default();
    let mut skips: Vec<OldestUnreadSkip> = b.skips.into_iter().take(MAX_SKIPS).collect();
    skips.extend(b.skip);
    let found = db::pool::with_user_db(&db_pool_manager, &session.user_hash, move |conn| {
        let folders: Vec<String> = db::folders::get_all_folders(conn)?
            .into_iter()
            .filter(crate::unread_badge::counts)
            .map(|f| f.name)
            .collect();
        oldest_unread_in(conn, &folders, &skips)
    })
    .await
    .map_err(|e| AppError::InternalError(format!("Database error: {e}")))?;
    let json = match found {
        Some((folder, uid)) => serde_json::json!({ "folder": folder, "uid": uid }),
        None => serde_json::Value::Null,
    };
    Ok(Json(json).into_response())
}

/// The oldest unread cached message among `folders`, except `skip`.
fn oldest_unread_in(
    conn: &rusqlite::Connection,
    folders: &[String],
    skips: &[OldestUnreadSkip],
) -> Result<Option<(String, u32)>, String> {
    if folders.is_empty() {
        return Ok(None);
    }
    let marks = vec!["?"; folders.len()].join(",");
    let not_skipped = " AND NOT (folder = ? AND uid = ?)".repeat(skips.len());
    let sql = format!(
        "SELECT folder, uid FROM messages WHERE folder IN ({marks}) AND flags NOT LIKE '%\\Seen%'{not_skipped} \
         ORDER BY date_epoch ASC, uid ASC LIMIT 1"
    );
    let mut params: Vec<rusqlite::types::Value> = folders.iter().map(|f| f.clone().into()).collect();
    for s in skips {
        params.push(s.folder.clone().into());
        params.push(i64::from(s.uid).into());
    }
    let mut stmt = conn.prepare(&sql).map_err(|e| format!("Database error: {e}"))?;
    let mut rows = stmt
        .query_map(rusqlite::params_from_iter(params), |row| Ok((row.get::<_, String>(0)?, row.get::<_, u32>(1)?)))
        .map_err(|e| format!("Database error: {e}"))?;
    rows.next().transpose().map_err(|e| format!("Database error: {e}"))
}

#[cfg(test)]
mod attachment_content_type_tests {
    #[test]
    fn prepared_body_keeps_cid_references_and_only_metadata() {
        use crate::imap::types::{ImapAttachment, ImapMessageBody};
        let body = ImapMessageBody {
            uid: 1,
            text_plain: None,
            text_html: Some(r#"<p>See:</p><img src="cid:ii_abc">"#.to_string()),
            attachments: vec![ImapAttachment {
                filename: Some("shot.png".to_string()),
                content_type: "image/png".to_string(),
                size: 3,
                data: vec![1, 2, 3],
                content_id: Some("ii_abc".to_string()),
            }],
            raw_headers: String::new(),
            pgp_status: None,
        };
        let p = super::prepare_body_for_cache(&body);
        // The HTML is cached as it came; the bytes go to inline_parts.
        assert_eq!(p.html.as_deref(), Some(r#"<p>See:</p><img src="cid:ii_abc">"#));
        assert_eq!(p.inline_parts.len(), 1);
        assert_eq!(p.inline_parts[0].data, vec![1, 2, 3]);
        assert_eq!(p.inline_parts[0].filename.as_deref(), Some("shot.png"));
        assert_eq!(p.inline_key, crate::inline_parts::key_for(&p.inline_parts));
        let json = p.attachments_json.unwrap();
        assert!(!json.contains("\"data\""), "attachment bytes must not be cached: {json}");
        let back: Vec<super::AttachmentMeta> = serde_json::from_str(&json).unwrap();
        assert_eq!(back[0].id, "0");
        assert_eq!(back[0].content_id.as_deref(), Some("ii_abc"));
        assert!(back[0].inline);
    }

    use super::attachment_content_type;

    #[test]
    fn normalizes_pdf_types() {
        assert_eq!(attachment_content_type("Application/PDF", None, b""), "application/pdf");
        assert_eq!(attachment_content_type("application/octet-stream", Some("Invoice.PDF"), b"%PDF-1.7"), "application/pdf");
    }

    #[test]
    fn does_not_trust_the_filename_alone() {
        assert_eq!(attachment_content_type("application/octet-stream", Some("invoice.pdf"), b"MZ\x90\0"), "application/octet-stream");
        assert_eq!(attachment_content_type("application/octet-stream", Some("notes.txt"), b"%PDF-1.7"), "application/octet-stream");
        assert_eq!(attachment_content_type("application/octet-stream", None, b"%PDF-1.7"), "application/octet-stream");
    }

    #[test]
    fn leaves_other_types_alone() {
        assert_eq!(attachment_content_type("image/png", Some("a.pdf"), b"%PDF-"), "image/png");
    }
}

#[cfg(test)]
mod pgp_mime_cache_tests {
    use super::is_pgp_mime;

    #[test]
    fn openpgp_mime_is_known_by_its_headers() {
        assert!(is_pgp_mime(
            "From: anna@provider.example\r\nContent-Type: multipart/encrypted;\r\n protocol=\"application/pgp-encrypted\";\r\n boundary=\"b\""
        ));
        assert!(is_pgp_mime(
            "Subject: Hi\r\nContent-Type: multipart/signed; micalg=pgp-sha512; protocol=\"application/pgp-signature\"; boundary=\"b\"\r\n"
        ));
    }

    #[test]
    fn other_messages_are_not() {
        assert!(!is_pgp_mime("Subject: Hi\r\nContent-Type: multipart/mixed; boundary=\"b\""));
        assert!(!is_pgp_mime("Content-Type: multipart/signed; protocol=\"application/pkcs7-signature\"; boundary=\"b\""));
        assert!(!is_pgp_mime("Subject: Hi"));
        assert!(!is_pgp_mime(""));
    }
}
