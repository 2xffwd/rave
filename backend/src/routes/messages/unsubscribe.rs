//! `POST /api/messages/{folder}/{uid}/unsubscribe`: leave the mailing list a
//! message came from (see `crate::unsubscribe`).
//!
//! The target is read again from the stored message, never taken from the
//! request. One-click (RFC 8058) is a POST from the server; otherwise a
//! `mailto:` address gets the unsubscribe mail, sent from the default identity.
//! A list that only offers a web page is opened by the client itself.

use axum::extract::Path;
use axum::response::{IntoResponse, Response};
use axum::{Extension, Json};
use serde::Serialize;

use super::{build_creds, cipher_for};
use crate::auth::session::SessionState;
use crate::db;
use crate::error::AppError;
use crate::folder_cipher::FolderId;
use crate::routes::send::{perform_send, SendCredentials, SendJob};
use crate::routes::AppServices;
use crate::unsubscribe::{parse, parse_mailto, post_one_click};

#[derive(Serialize)]
struct UnsubscribeResponse {
    /// "one_click" (POSTed to the list) or "mailto" (unsubscribe mail sent).
    method: &'static str,
    /// The address the unsubscribe mail went to (mailto only).
    to: Option<String>,
}

pub async fn unsubscribe(
    Extension(session): Extension<SessionState>,
    services: AppServices,
    Path((folder_id, uid)): Path<(FolderId, u32)>,
) -> Result<Response, AppError> {
    let folder = cipher_for(&session).decrypt(&folder_id)?;

    let (raw, excluded, default_identity) = {
        let folder = folder.clone();
        let user_hash = session.user_hash.clone();
        db::pool::with_user_db(&services.db_pool_manager, &session.user_hash, move |conn| {
            crate::folder_kind::load_flags(&user_hash, conn);
            let excluded = crate::folder_kind::is_excluded(&user_hash, &folder);
            let raw = db::messages::get_cached_body(conn, &folder, uid)?.and_then(|b| b.raw_headers);
            let default_identity = db::identities::list_identities(conn)?.into_iter().find(|i| i.is_default).map(|i| i.id);
            Ok::<_, String>((raw, excluded, default_identity))
        })
        .await
        .map_err(AppError::InternalError)?
    };
    // Unsubscribing confirms the address to the sender: never from spam or deleted mail.
    if excluded {
        return Err(AppError::BadRequest("Not available for mail in Junk or Trash".to_string()));
    }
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
    let info = parse(&raw).ok_or_else(|| AppError::NotFound("This message has no unsubscribe link".to_string()))?;

    let mut post_error = None;
    if info.one_click
        && let Some(url) = info.http.as_deref()
    {
        match post_one_click(url).await {
            Ok(status) => {
                tracing::info!(uid, status, "One-click unsubscribe sent");
                services.db_pool_manager.stats().bump(&session.user_hash, crate::internal_stats::Key::Unsubscribed);
                return Ok(Json(UnsubscribeResponse { method: "one_click", to: None }).into_response());
            }
            Err(e) => {
                tracing::warn!(uid, error = %e, "One-click unsubscribe failed");
                post_error = Some(e.to_string());
            }
        }
    }

    // No one-click (or it failed): the mailto address, if any.
    let Some(target) = info.mailto.as_deref().and_then(parse_mailto) else {
        return Err(match post_error {
            Some(e) => AppError::ServiceUnavailable(format!("The unsubscribe request failed ({e})")),
            None => AppError::BadRequest("This list can only be left on its web page".to_string()),
        });
    };
    let job = SendJob {
        to: vec![target.to.clone()],
        cc: vec![],
        bcc: vec![],
        subject: target.subject,
        text_body: if target.body.is_empty() { "unsubscribe\r\n".to_string() } else { target.body },
        html_body: None,
        in_reply_to: None,
        references: None,
        draft_id: None,
        from_identity_id: default_identity,
        pgp: None,
        calendar: None,
    };
    let creds = SendCredentials::for_session(&session);
    perform_send(
        &services.config,
        &services.transport,
        &services.smtp_client,
        &services.imap_client,
        &services.db_pool_manager,
        &creds,
        job,
    )
    .await?;
    services.db_pool_manager.stats().bump(&session.user_hash, crate::internal_stats::Key::Unsubscribed);
    Ok(Json(UnsubscribeResponse { method: "mailto", to: Some(target.to) }).into_response())
}
