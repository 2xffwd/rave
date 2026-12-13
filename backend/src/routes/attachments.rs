use std::sync::Arc;

use axum::extract::Path as AxumPath;
use axum::extract::Multipart;
use axum::response::{IntoResponse, Response};
use axum::{Extension, Json};
use serde::Serialize;

use crate::auth::session::SessionState;
use crate::config::AppConfig;
use crate::db;
use crate::error::AppError;

use super::draft_paths;

/// Maximum attachment file size: 25 MB.
pub(crate) const MAX_ATTACHMENT_SIZE: usize = 25 * 1024 * 1024;
/// One upload request: one file at the most size, with the multipart framing
/// (the app puts files up one a request, so a proxy's limit in front fits).
pub(crate) const MAX_UPLOAD_BODY: usize = MAX_ATTACHMENT_SIZE + 1024 * 1024;

#[derive(Debug, Serialize)]
pub(crate) struct UploadResponse {
    id: String,
    filename: String,
    content_type: String,
    size: i64,
}

#[derive(Debug, Serialize)]
struct AttachmentItem {
    id: String,
    filename: String,
    content_type: String,
    size: i64,
    created_at: String,
}

#[derive(Debug, Serialize)]
struct DeleteResponse {
    status: String,
}

/// A file to put on a draft.
pub(crate) struct NewDraftFile {
    pub filename: String,
    pub content_type: String,
    pub data: Vec<u8>,
}

/// Put files on a draft as an upload does: each written under the draft's
/// attachment directory with a fresh id as its name (never the file's own
/// name) and listed in `draft_attachments`, where Send and the compose window
/// find them. Also used by AI agents' drafts (`crate::mcp`).
pub(crate) async fn stage_files(
    config: &AppConfig,
    db_pool_manager: &db::pool::DbPoolManager,
    user_hash: &str,
    draft_uuid: uuid::Uuid,
    files: Vec<NewDraftFile>,
) -> Result<Vec<UploadResponse>, AppError> {
    let att_dir = draft_paths::attachment_dir(&config.data_dir, user_hash, draft_uuid)?;
    tokio::fs::create_dir_all(&att_dir)
        .await
        .map_err(|e| AppError::InternalError(format!("Failed to create attachment dir: {e}")))?;

    let mut saved = Vec::new();
    for f in files {
        let att_id = uuid::Uuid::new_v4().to_string();
        let file_path = att_dir.join(&att_id);

        tokio::fs::write(&file_path, &f.data)
            .await
            .map_err(|e| AppError::InternalError(format!("Failed to write attachment: {e}")))?;

        let size = f.data.len() as i64;

        saved.push((att_id, f.filename, f.content_type, size, file_path.to_str().unwrap_or("").to_string()));
    }

    let draft_id = draft_uuid.to_string();
    db::pool::with_user_db(db_pool_manager, user_hash, {
        let saved = saved.clone();
        move |conn| {
            for (att_id, filename, content_type, size, file_path) in &saved {
                db::drafts::add_draft_attachment(
                    conn, att_id, &draft_id, filename, content_type, *size, file_path,
                )?;
            }
            Ok(())
        }
    })
    .await
    .map_err(AppError::InternalError)?;

    Ok(saved
        .into_iter()
        .map(|(id, filename, content_type, size, _)| UploadResponse { id, filename, content_type, size })
        .collect())
}

/// Handler for `GET /api/drafts/{draft_uuid}/attachments`.
///
/// Returns all staged attachments for the given draft UUID.
pub async fn list_attachments(
    Extension(session): Extension<SessionState>,
    Extension(db_pool_manager): Extension<Arc<db::pool::DbPoolManager>>,
    AxumPath(draft_uuid): AxumPath<String>,
) -> Result<Response, AppError> {
    let draft_uuid = draft_paths::parse_draft_id(&draft_uuid)?.to_string();
    let rows = db::pool::with_user_db(&db_pool_manager, &session.user_hash, move |conn| {
        db::drafts::get_draft_attachments(conn, &draft_uuid)
    })
    .await
    .map_err(AppError::InternalError)?;

    let items: Vec<AttachmentItem> = rows
        .into_iter()
        .map(|a| AttachmentItem {
            id: a.id,
            filename: a.filename,
            content_type: a.content_type,
            size: a.size,
            created_at: a.created_at,
        })
        .collect();

    Ok(Json(serde_json::json!({ "attachments": items })).into_response())
}

/// Handler for `POST /api/drafts/{draft_uuid}/attachments`.
///
/// Accepts a multipart upload containing one or more files. Each file is
/// saved to disk and recorded in the `draft_attachments` table.
/// `add_draft_attachment` auto-creates the staging row so there is no
/// need to check for an existing draft record.
pub async fn upload_attachment(
    Extension(session): Extension<SessionState>,
    Extension(config): Extension<Arc<AppConfig>>,
    Extension(db_pool_manager): Extension<Arc<db::pool::DbPoolManager>>,
    AxumPath(draft_id): AxumPath<String>,
    mut multipart: Multipart,
) -> Result<Response, AppError> {
    // Draft ids are client-supplied: validate before using them in a path.
    let draft_uuid = draft_paths::parse_draft_id(&draft_id)?;

    let mut files = Vec::new();

    while let Some(field) = multipart
        .next_field()
        .await
        .map_err(|e| AppError::BadRequest(format!("Invalid multipart data: {e}")))?
    {
        let filename = field
            .file_name()
            .unwrap_or("unnamed")
            .to_string();
        let content_type = field
            .content_type()
            .unwrap_or("application/octet-stream")
            .to_string();

        let data = field
            .bytes()
            .await
            .map_err(|e| AppError::BadRequest(format!("Failed to read field data: {e}")))?;

        if data.len() > MAX_ATTACHMENT_SIZE {
            return Err(AppError::BadRequest(format!(
                "File '{}' exceeds maximum size of 25 MB",
                filename
            ))
            .with_code(crate::error::codes::ATTACHMENT_TOO_LARGE)
            .with_detail(filename));
        }

        files.push(NewDraftFile { filename, content_type, data: data.into() });
    }

    if files.is_empty() {
        return Err(AppError::BadRequest("No files uploaded".to_string()));
    }

    let uploaded = stage_files(&config, &db_pool_manager, &session.user_hash, draft_uuid, files).await?;

    Ok(Json(serde_json::json!({
        "attachments": uploaded,
    }))
    .into_response())
}

/// Handler for `GET /api/drafts/{draft_id}/attachments/{attachment_id}/content`.
///
/// Serves the raw file content of a draft attachment for inline preview.
pub async fn get_attachment_content(
    Extension(session): Extension<SessionState>,
    Extension(db_pool_manager): Extension<Arc<db::pool::DbPoolManager>>,
    AxumPath((draft_id, attachment_id)): AxumPath<(String, String)>,
) -> Result<Response, AppError> {
    let draft_id = draft_paths::parse_draft_id(&draft_id)?.to_string();
    let attachments = db::pool::with_user_db(&db_pool_manager, &session.user_hash, move |conn| {
        db::drafts::get_draft_attachments(conn, &draft_id)
    })
    .await
    .map_err(AppError::InternalError)?;

    let attachment = attachments
        .iter()
        .find(|a| a.id == attachment_id)
        .ok_or_else(|| AppError::NotFound("Attachment not found".to_string()))?;

    let data = tokio::fs::read(&attachment.file_path)
        .await
        .map_err(|e| AppError::InternalError(format!("Failed to read attachment file: {e}")))?;

    // A forwarded attachment is someone else's file: served like one.
    let mut res = crate::routes::untrusted::file_response(data, &attachment.content_type, &attachment.filename);
    res.headers_mut()
        .insert(axum::http::header::CACHE_CONTROL, axum::http::HeaderValue::from_static("private, max-age=3600"));
    Ok(res)
}

/// Handler for `DELETE /api/drafts/{draft_id}/attachments/{attachment_id}`.
///
/// Removes an attachment from the database and deletes the file from disk.
pub async fn delete_attachment(
    Extension(session): Extension<SessionState>,
    Extension(db_pool_manager): Extension<Arc<db::pool::DbPoolManager>>,
    AxumPath((draft_id, attachment_id)): AxumPath<(String, String)>,
) -> Result<Response, AppError> {
    let draft_id = draft_paths::parse_draft_id(&draft_id)?.to_string();
    // Get the attachment record so we can find the file path.
    let attachments = db::pool::with_user_db(&db_pool_manager, &session.user_hash, {
        let draft_id = draft_id.clone();
        move |conn| db::drafts::get_draft_attachments(conn, &draft_id)
    })
    .await
    .map_err(AppError::InternalError)?;

    let attachment = attachments
        .iter()
        .find(|a| a.id == attachment_id)
        .ok_or_else(|| AppError::NotFound("Attachment not found".to_string()))?;

    // Delete file from disk (best-effort).
    let file_path = attachment.file_path.clone();
    if let Err(e) = tokio::fs::remove_file(&file_path).await {
        tracing::warn!(error = %e, path = %file_path, "Failed to delete attachment file from disk");
    }

    // Delete from DB.
    db::pool::with_user_db(&db_pool_manager, &session.user_hash, {
        let attachment_id = attachment_id.clone();
        move |conn| db::drafts::delete_draft_attachment(conn, &attachment_id)
    })
    .await
    .map_err(AppError::InternalError)?;

    Ok(Json(DeleteResponse {
        status: "deleted".to_string(),
    })
    .into_response())
}
