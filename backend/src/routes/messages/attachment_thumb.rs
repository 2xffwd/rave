//! `GET /api/messages/{folder}/{uid}/attachments/{index}/thumb?size=small|grid`:
//! the thumbnail of a mail attachment (issue #115) for the rows and tiles
//! of Files → Mail attachments: a picture's own, a HEIC photo's, a PSD's
//! composite, a JPEG 2000 picture's, the first page of a PDF or (with an office converter) an
//! Office document, or (with ffmpeg) a frame of a video, at most 256 px,
//! JPEG or PNG. The attachment is read from the user's own mailbox as the
//! download route reads it and made into a thumbnail by `files::thumbs`
//! (pictures in the server; HEIC, PSD, JPEG 2000, PDF and video in the limited worker,
//! one per user; Office through the preview's converter and cache), kept as
//! `files::mail_thumbs` says.
//!
//! Both sizes are the same 256 px picture today (the rows show it at 32 px,
//! the tiles larger); `size` is there so a smaller one can come without a
//! new route. 415 `FILES_NO_THUMBNAIL` for what has none: not a file this
//! server makes thumbnails of, too large, broken, mail machinery (keys,
//! signatures, an encrypted message's parts: those are decrypted in the
//! browser and never get a server thumbnail). 503 `PREVIEW_BUSY` with
//! `Retry-After` while the office converter is busy: none yet, asked again.

use axum::extract::{Path, Query};
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::{Extension, body::Body};
use serde::Deserialize;

use super::office_preview::status;
use crate::auth::session::SessionState;
use crate::error::AppError;
use crate::files::{kinds, mail_thumbs, thumbs};
use crate::folder_cipher::FolderId;
use crate::routes::AppServices;
use crate::routes::files::codes;

#[derive(Debug, Deserialize, Default)]
pub struct ThumbQuery {
    /// `small` (a row, the default) or `grid` (a tile).
    pub size: Option<String>,
}

/// Cached for good: the key names one message under one UIDVALIDITY.
const LASTING: &str = "private, max-age=31536000, immutable";
/// By content: the message is fetched again to know it is the same.
const REVALIDATE: &str = "private, no-cache";

fn no_thumb() -> AppError {
    status(StatusCode::UNSUPPORTED_MEDIA_TYPE, codes::NO_THUMBNAIL, "This attachment has no thumbnail")
}

pub async fn thumb(
    Extension(session): Extension<SessionState>,
    services: AppServices,
    Path((folder_id, uid, attachment_id)): Path<(FolderId, u32, String)>,
    Query(q): Query<ThumbQuery>,
    headers: HeaderMap,
) -> Result<Response, AppError> {
    if !matches!(q.size.as_deref(), None | Some("small" | "grid")) {
        return Err(AppError::BadRequest("size is small or grid".into()));
    }
    // The session's own folder ids only (they are encrypted per session).
    let folder = super::cipher_for(&session).decrypt(&folder_id)?;
    let part: usize = attachment_id.parse().map_err(|_| AppError::BadRequest(format!("Invalid attachment id: {attachment_id}")))?;
    if services.db_pool_manager.gate().is_deleted(&session.user_hash) {
        return Err(AppError::NotFound("This user's data is being removed".into()));
    }
    let Some(dir) = mail_thumbs::dir_for(&services.config.data_dir, &session.user_hash) else {
        return Err(AppError::NotFound("No data directory for this user".into()));
    };
    let name = folder.clone();
    let uid_validity = crate::db::pool::with_user_db(&services.db_pool_manager, &session.user_hash, move |c| {
        Ok(crate::db::folders::get_folder(c, &name)?.map_or(0, |f| f.uid_validity))
    })
    .await
    .map_err(AppError::InternalError)?;

    // Known UIDVALIDITY: the key is the message's, and answers without IMAP.
    let lasting = (uid_validity != 0).then(|| mail_thumbs::message_key(&folder, uid_validity, uid, part));
    if let Some(key) = &lasting {
        if let Some(r) = not_modified(&headers, key, LASTING) {
            return Ok(r);
        }
        if let Some(cached) = thumbs::read_cached(&dir.join(key)).await.map_err(io_error)? {
            return answer(cached, key, LASTING);
        }
    }

    let _slot = mail_thumbs::fetch_slot(&session.user_hash).await;
    // Made by another request while this one waited.
    if let Some(key) = &lasting
        && let Some(cached) = thumbs::read_cached(&dir.join(key)).await.map_err(io_error)?
    {
        return answer(cached, key, LASTING);
    }
    let (_, attachment) = super::fetch_attachment(&session, &services.imap_client, &folder_id, uid, &attachment_id).await?;
    let (key, cache) = match lasting {
        Some(k) => (k, LASTING),
        None => {
            let k = mail_thumbs::content_key(&attachment.data);
            if let Some(r) = not_modified(&headers, &k, REVALIDATE) {
                return Ok(r);
            }
            (k, REVALIDATE)
        }
    };
    let path = dir.join(&key);
    let fresh = !path.exists();
    let ct = super::attachment_content_type(&attachment.content_type, attachment.filename.as_deref(), &attachment.data);
    let made = if kinds::is_mail_part(attachment.filename.as_deref().unwrap_or(""), &ct) {
        // Keys, signatures, an encrypted message's parts: never decoded here.
        thumbs::write_cached(&path, &[]).await;
        None
    } else {
        // Office documents through the preview's converter and cache,
        // videos through ffmpeg, as in Files.
        let gate = services.db_pool_manager.gate().clone();
        let user_hash = session.user_hash.clone();
        let may_cache = move || crate::db::pool::valid_user_hash(&user_hash) && !gate.is_deleted(&user_hash);
        let maker = thumbs::Maker { user: &session.user_hash, office: services.office_preview.as_deref(), may_cache: &may_cache };
        let name = attachment.filename.as_deref().unwrap_or("");
        match thumbs::thumbnail(&maker, thumbs::Source::Bytes(&attachment.data), &ct, name, &path).await {
            Ok(made) => made,
            Err(e) if thumbs::is_busy(&e) => return Ok(crate::routes::files::thumb_busy()),
            Err(e) => return Err(io_error(e)),
        }
    };
    if fresh && path.exists() {
        tokio::task::spawn_blocking(move || mail_thumbs::evict(&dir, mail_thumbs::CACHE_BYTES, mail_thumbs::MAX_ENTRIES, &path));
    }
    answer(made, &key, cache)
}

fn io_error(e: std::io::Error) -> AppError {
    tracing::error!(error = %e, "A mail attachment's thumbnail could not be made");
    AppError::InternalError("The thumbnail could not be made".into())
}

fn etag_of(key: &str) -> Option<HeaderValue> {
    HeaderValue::from_str(&format!("\"t-{key}\"")).ok()
}

/// 304 when the browser already has the thumbnail `key`.
fn not_modified(headers: &HeaderMap, key: &str, cache: &'static str) -> Option<Response> {
    let inm = headers.get(header::IF_NONE_MATCH)?.to_str().ok()?;
    if !crate::routes::files::etag_listed(inm, &format!("t-{key}"), true) {
        return None;
    }
    let mut res = StatusCode::NOT_MODIFIED.into_response();
    let h = res.headers_mut();
    if let Some(e) = etag_of(key) {
        h.insert(header::ETAG, e);
    }
    h.insert(header::CACHE_CONTROL, HeaderValue::from_static(cache));
    Some(res)
}

fn answer(made: Option<thumbs::Thumb>, key: &str, cache: &'static str) -> Result<Response, AppError> {
    let Some(t) = made else { return Err(no_thumb()) };
    let mut res = Response::new(Body::from(t.bytes));
    let h = res.headers_mut();
    h.insert(header::CONTENT_TYPE, HeaderValue::from_static(t.mime));
    if let Some(e) = etag_of(key) {
        h.insert(header::ETAG, e);
    }
    h.insert(header::CACHE_CONTROL, HeaderValue::from_static(cache));
    crate::routes::untrusted::harden(h);
    Ok(res)
}
