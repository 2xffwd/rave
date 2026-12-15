//! `GET /api/messages/{folder}/{uid}/attachments/{index}/preview.jpg`: a
//! HEIC/HEIF attachment (an iPhone photo), a Photoshop file (PSD/PSB, its
//! composite) or a JPEG 2000 file as JPEG for the preview, since only Safari
//! shows HEIC and no browser PSD or (any longer) JPEG 2000. Converted by the
//! OCR worker process (`crate::ocr::render`; HEIC with cargo feature `heic`,
//! capability `heic_preview`; PSD and JPEG 2000 in every build,
//! capabilities `psd_preview` and `jp2_preview`), never in the server.

use std::sync::Arc;

use axum::Extension;
use axum::extract::Path;
use axum::http::{HeaderValue, StatusCode, header};
use axum::response::Response;

use super::office_preview::{busy, pdf_stem, status};
use crate::auth::session::SessionState;
use crate::error::AppError;
use crate::folder_cipher::FolderId;
use crate::imap::client::ImapClient;
use crate::ocr::{OcrError, render};

pub async fn preview_jpg(
    Extension(session): Extension<SessionState>,
    Extension(imap_client): Extension<Arc<dyn ImapClient>>,
    Path((folder_id, uid, attachment_id)): Path<(FolderId, u32, String)>,
) -> Result<Response, AppError> {
    let (index, attachment) = super::fetch_attachment(&session, &imap_client, &folder_id, uid, &attachment_id).await?;
    let stem = attachment.filename.as_deref().map(pdf_stem).filter(|s| !s.trim().is_empty()).unwrap_or_else(|| format!("attachment_{index}"));
    // The attachment never changes: the browser may keep the JPEG a while.
    heic_jpeg(&session.user_hash, &attachment.data, &stem, None).await
}

/// `data` (a HEIC/HEIF picture, PSD/PSB or JPEG 2000 file, checked by its first bytes) as a JPEG
/// response named `stem.jpg`, or the error the client shows its download
/// fallback for. `etag`: sent along, with `no-cache` (Files); without one the
/// answer is kept for an hour. One conversion at a time per `user` (the
/// user hash). Shared with Files (`/api/files/{id}/preview.jpg`).
pub(crate) async fn heic_jpeg(user: &str, data: &[u8], stem: &str, etag: Option<HeaderValue>) -> Result<Response, AppError> {
    // A Photoshop file: only its composite goes to the worker.
    let flat;
    let data = if render::is_psd(data) {
        flat = crate::files::thumbs::without_layers(crate::files::thumbs::Source::Bytes(data))
            .await
            .map_err(|_| status(StatusCode::UNPROCESSABLE_ENTITY, "PREVIEW_UNREADABLE", "The picture cannot be read"))?
            .ok_or_else(|| status(StatusCode::PAYLOAD_TOO_LARGE, "PREVIEW_TOO_LARGE", "The picture is too large to preview"))?;
        &flat[..]
    } else {
        data
    };
    if !render::converts(data) {
        if render::is_heif(data) {
            return Err(AppError::NotFound("HEIC previews are not in this build".into()));
        }
        return Err(status(StatusCode::UNSUPPORTED_MEDIA_TYPE, "PREVIEW_UNSUPPORTED_TYPE", "Not a HEIC, PSD or JPEG 2000 picture"));
    }
    if data.len() as u64 > render::MAX_BYTES {
        return Err(status(StatusCode::PAYLOAD_TOO_LARGE, "PREVIEW_TOO_LARGE", "The picture is too large to preview"));
    }
    let jpeg = match render::picture_to_jpeg(user, data, render::PREVIEW_SIDE, render::PREVIEW_QUALITY).await {
        Ok(jpeg) => jpeg,
        Err(e) => {
            if !matches!(e, OcrError::Unreadable(_)) {
                tracing::warn!(error = %e, size = data.len(), "HEIC/PSD/JPEG 2000 preview failed");
            }
            return match e {
                OcrError::Unreadable(_) => Err(status(StatusCode::UNPROCESSABLE_ENTITY, "PREVIEW_UNREADABLE", "The picture cannot be read")),
                OcrError::Timeout => Err(status(StatusCode::GATEWAY_TIMEOUT, "PREVIEW_TIMEOUT", "The conversion took too long")),
                OcrError::Busy => Ok(busy(StatusCode::SERVICE_UNAVAILABLE, "Other pictures are being converted", "5")),
                OcrError::Failed(_) => Err(status(StatusCode::BAD_GATEWAY, "PREVIEW_FAILED", "The picture could not be converted")),
            };
        }
    };
    let mut res = Response::builder()
        // Only ever a JPEG (the worker's output is checked).
        .header(header::CONTENT_TYPE, "image/jpeg")
        .header(header::CONTENT_DISPOSITION, super::inline_image::content_disposition(&format!("{stem}.jpg")))
        .header(header::CACHE_CONTROL, if etag.is_some() { "private, no-cache" } else { "private, max-age=3600" })
        .body(axum::body::Body::from(jpeg))
        .map_err(|e| AppError::InternalError(format!("Failed to build response: {e}")))?;
    if let Some(e) = etag {
        res.headers_mut().insert(header::ETAG, e);
    }
    crate::routes::untrusted::harden(res.headers_mut());
    Ok(res)
}
