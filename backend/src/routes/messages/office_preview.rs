//! `GET /api/messages/{folder}/{uid}/attachments/{index}/preview.pdf`: an
//! office attachment as PDF for the preview (see `crate::office_preview`).

use std::sync::Arc;

use axum::Extension;
use axum::extract::Path;
use axum::http::{HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};

use crate::auth::session::SessionState;
use crate::error::AppError;
use crate::folder_cipher::FolderId;
use crate::imap::client::ImapClient;
use crate::office_preview::{ConvertError, OfficePreview, looks_like, office_extension};

pub(crate) fn status(status: StatusCode, code: &'static str, message: impl Into<String>) -> AppError {
    AppError::Status { status, code, message: message.into() }
}

/// 429 (this user) or 503 (everyone) with `Retry-After`.
pub(crate) fn busy(code: StatusCode, message: &str, retry_after: &'static str) -> Response {
    let mut res = status(code, "PREVIEW_BUSY", message).into_response();
    res.headers_mut().insert(header::RETRY_AFTER, HeaderValue::from_static(retry_after));
    res
}

pub async fn preview_pdf(
    Extension(session): Extension<SessionState>,
    Extension(imap_client): Extension<Arc<dyn ImapClient>>,
    Extension(db_pool_manager): Extension<Arc<crate::db::pool::DbPoolManager>>,
    Extension(converter): Extension<Option<Arc<OfficePreview>>>,
    Path((folder_id, uid, attachment_id)): Path<(FolderId, u32, String)>,
) -> Result<Response, AppError> {
    let Some(converter) = converter else {
        return Err(AppError::NotFound("Office previews are not enabled on this server".into()));
    };
    // Counted before the attachment is fetched from IMAP.
    let Some(_slot) = converter.begin(&session.user_hash) else {
        return Ok(busy(StatusCode::TOO_MANY_REQUESTS, "Other previews are still being converted", "5"));
    };
    let (index, attachment) = super::fetch_attachment(&session, &imap_client, &folder_id, uid, &attachment_id).await?;

    let Some(ext) = office_extension(&attachment.content_type, attachment.filename.as_deref()).filter(|e| converter.handles(e)) else {
        return Err(status(StatusCode::UNSUPPORTED_MEDIA_TYPE, "PREVIEW_UNSUPPORTED_TYPE", "Not an office document"));
    };
    if attachment.data.is_empty() {
        return Err(status(StatusCode::UNPROCESSABLE_ENTITY, "PREVIEW_UNREADABLE", "The attachment is empty"));
    }
    if attachment.data.len() as u64 > converter.max_bytes {
        return Err(status(StatusCode::PAYLOAD_TOO_LARGE, "PREVIEW_TOO_LARGE", "The attachment is too large to preview"));
    }
    // LibreOffice goes by the content, not the name: an HTML file named
    // .doc would be read as HTML. Only files that start like their format.
    if !looks_like(ext, &attachment.data) {
        return Err(status(StatusCode::UNSUPPORTED_MEDIA_TYPE, "PREVIEW_UNSUPPORTED_TYPE", "Not an office document"));
    }

    let stem = attachment.filename.as_deref().map(pdf_stem).filter(|s| !s.trim().is_empty()).unwrap_or_else(|| format!("attachment_{index}"));
    converted_pdf(&session, &db_pool_manager, &converter, ext, &attachment.data, &stem).await
}

/// The file name's stem, safe in a `Content-Disposition` header.
pub(crate) fn pdf_stem(filename: &str) -> String {
    filename
        .rsplit_once('.')
        .map(|(s, _)| s)
        .unwrap_or(filename)
        .chars()
        .filter(|c| !c.is_ascii_control() && *c != '"' && *c != '\\')
        .collect()
}

/// `data` (an office file of type `ext`, checked) converted to PDF for
/// pdf.js, or the error the client shows its download fallback for. Shared
/// by mail attachments and Files (`/api/files/{id}/preview.pdf`).
pub(crate) async fn converted_pdf(
    session: &SessionState,
    db_pool_manager: &crate::db::pool::DbPoolManager,
    converter: &OfficePreview,
    ext: &'static str,
    data: &[u8],
    stem: &str,
) -> Result<Response, AppError> {
    let gate = db_pool_manager.gate().clone();
    let user_hash = session.user_hash.clone();
    let converted = converter
        .pdf(&session.user_hash, ext, data, || crate::db::pool::valid_user_hash(&user_hash) && !gate.is_deleted(&user_hash))
        .await;
    let pdf = match converted {
        Ok(pdf) => pdf,
        Err(e) => {
            // The details (converter URLs, its messages) stay in the log.
            if !matches!(e, ConvertError::NotCached | ConvertError::Unsupported) {
                tracing::warn!(error = %e, ext, size = data.len(), "Office preview failed");
            }
            return match e {
                ConvertError::Busy => Ok(busy(StatusCode::SERVICE_UNAVAILABLE, "The office converter is busy", "10")),
                ConvertError::Timeout => Err(status(StatusCode::GATEWAY_TIMEOUT, "PREVIEW_TIMEOUT", "The conversion took too long")),
                ConvertError::Unreadable(_) => Err(status(StatusCode::UNPROCESSABLE_ENTITY, "PREVIEW_UNREADABLE", "The document cannot be converted")),
                ConvertError::Down(_) => Err(AppError::ServiceUnavailable("The office converter is not reachable".into())),
                ConvertError::Failed(_) => Err(status(StatusCode::BAD_GATEWAY, "PREVIEW_FAILED", "The document could not be converted")),
                // Cache-only previews (OFFICE_PREVIEW_CACHE_ONLY) and none
                // cached: the client shows its download fallback.
                ConvertError::NotCached => Err(status(StatusCode::NOT_FOUND, "PREVIEW_NOT_CACHED", "No preview of this document")),
                ConvertError::Unsupported => Err(status(StatusCode::UNSUPPORTED_MEDIA_TYPE, "PREVIEW_UNSUPPORTED_TYPE", "Not an office document")),
            };
        }
    };

    let mut res = Response::builder()
        // Only ever a PDF (checked), for pdf.js; never HTML.
        .header("content-type", "application/pdf")
        // RFC 5987: a name with å, ä or ö is not a valid header value as is.
        .header("content-disposition", super::inline_image::content_disposition(&format!("{stem}.pdf")))
        .header("cache-control", "private, no-cache")
        .body(axum::body::Body::from(pdf))
        .map_err(|e| AppError::InternalError(format!("Failed to build response: {e}")))?;
    crate::routes::untrusted::harden(res.headers_mut());
    Ok(res)
}
