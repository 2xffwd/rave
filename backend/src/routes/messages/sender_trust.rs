//! `POST`/`DELETE /api/messages/{folder}/{uid}/sender-trust`: trust, or stop
//! trusting, the server whose `Authentication-Results` header a message
//! carries (see `crate::sender_trust`).
//!
//! The server and its scope (direct mail, or the connected account the
//! message was fetched from) are read again from the stored message, never
//! taken from the request. Returns the message's sender trust as it is now.

use axum::extract::Path;
use axum::response::{IntoResponse, Response};
use axum::{Extension, Json};

use super::{build_creds, cipher_for};
use crate::auth::session::SessionState;
use crate::db;
use crate::error::AppError;
use crate::folder_cipher::FolderId;
use crate::routes::AppServices;
use crate::sender_trust::{self, MessageFacts, TrustedBy, DIRECT};

pub async fn trust_server(session: Extension<SessionState>, services: AppServices, path: Path<(FolderId, u32)>) -> Result<Response, AppError> {
    change(session, services, path, true).await
}

pub async fn untrust_server(session: Extension<SessionState>, services: AppServices, path: Path<(FolderId, u32)>) -> Result<Response, AppError> {
    change(session, services, path, false).await
}

async fn change(
    Extension(session): Extension<SessionState>,
    services: AppServices,
    Path((folder_id, uid)): Path<(FolderId, u32)>,
    trust: bool,
) -> Result<Response, AppError> {
    let folder = cipher_for(&session).decrypt(&folder_id)?;
    let (msg, raw) = {
        let folder = folder.clone();
        db::pool::with_user_db(&services.db_pool_manager, &session.user_hash, move |conn| {
            let msg = db::messages::get_single_message(conn, &folder, uid)?;
            let raw = db::messages::get_cached_body(conn, &folder, uid)?.and_then(|b| b.raw_headers);
            Ok::<_, String>((msg, raw))
        })
        .await
        .map_err(AppError::InternalError)?
    };
    let msg = msg.ok_or_else(|| AppError::NotFound(format!("Message UID {uid} not found")))?;
    let raw = match raw.filter(|r| !r.is_empty()) {
        Some(r) => r,
        None => {
            let creds = build_creds(&session);
            services
                .imap_client
                .fetch_body(&creds, &folder, uid)
                .await
                .map_err(|e| AppError::ServiceUnavailable(format!("IMAP error: {e}")))?
                .raw_headers
        }
    };

    let admin_ids = sender_trust::parse_id_list(&services.config.trusted_authserv_ids);
    let login = session.email.clone();
    let result = db::pool::with_user_db(&services.db_pool_manager, &session.user_hash, move |conn| {
        let token = sender_trust::fetch_token_in(&raw);
        let scope = sender_trust::scope_for(conn, &admin_ids, msg.message_id.as_deref(), msg.fetched_from.as_deref(), token.as_deref())?;
        let sel = sender_trust::select(&raw, &scope);
        let account = sel.account_id.unwrap_or(DIRECT);
        let now = crate::body_cache::now();
        if trust {
            // Only the newest header's server, and only when it names one.
            let Some(id) = sel.candidate.as_deref().filter(|id| !id.is_empty()) else {
                return Ok(Err("This message has no server to trust"));
            };
            sender_trust::set_user_trusted(conn, account, id, true, now)?;
        } else {
            if sel.trusted_by != Some(TrustedBy::User) {
                return Ok(Err("This server was not trusted by you"));
            }
            // The ids that made it trusted (equal, or the same domain).
            for id in sender_trust::user_trusted(conn, account)? {
                if sender_trust::id_matches(sel.authserv_id.as_deref(), &id) {
                    sender_trust::set_user_trusted(conn, account, &id, false, now)?;
                }
            }
        }
        let facts = MessageFacts {
            folder: &msg.folder,
            raw_headers: &raw,
            from_name: &msg.from_name,
            from_address: &msg.from_address,
            message_id: msg.message_id.as_deref(),
            fetched_from: msg.fetched_from.as_deref(),
        };
        Ok::<_, String>(Ok(sender_trust::for_message(conn, &admin_ids, &login, &facts)?))
    })
    .await
    .map_err(AppError::InternalError)?;
    match result {
        Ok(trust) => Ok(Json(trust).into_response()),
        Err(why) => Err(AppError::BadRequest(why.to_string())),
    }
}
