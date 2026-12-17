//! Files (issue #79): `/api/files`, each user's own files and folders, with
//! versions, a trash, tags and a quota (see `crate::files`), and the
//! read-only places that list what is already stored elsewhere (mail
//! attachments). 404 `FILES_DISABLED` unless `FILES_ENABLED`.
//!
//! Content is never shown inline from Rave's origin: downloads are
//! `attachment`, `nosniff` and sandboxed like mail attachments.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use axum::body::Body;
use axum::extract::{Path, Query, Request};
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use axum::{Extension, Json};
use futures::StreamExt;
use rusqlite::Connection;
use serde::{Deserialize, Serialize};

use super::AppServices;
use crate::auth::session::SessionState;
use crate::config::AppConfig;
use crate::db::tags::MessageTag;
use crate::error::AppError;
use crate::files::db::{self as fdb, FileRow, FilesError, NewContent, OnExisting, VersionRow};
use crate::files::store::{self, StageError, Store};
use crate::files::blank::Blank;
use crate::files::{image_edit, kinds, names, query};
use crate::folder_cipher::FolderCipher;
use crate::realtime::events::MailEvent;
use crate::search::highlight::{Highlighter, Target};

/// Items per page at most.
const MAX_LIMIT: u32 = 500;
/// The default folder of *Save to Files* from mail.
pub const SAVED_FROM_MAIL: &str = "Saved from mail";
/// Trash in `FilesChanged.folders`.
pub(crate) const TRASH: i64 = -1;

pub mod codes {
    pub const DISABLED: &str = "FILES_DISABLED";
    pub const NOT_FOUND: &str = "FILES_NOT_FOUND";
    pub const BAD_NAME: &str = "FILES_BAD_NAME";
    pub const NAME_TAKEN: &str = "FILES_NAME_TAKEN";
    pub const NOT_A_FOLDER: &str = "FILES_NOT_A_FOLDER";
    pub const MOVE_INTO_ITSELF: &str = "FILES_MOVE_INTO_ITSELF";
    pub const IN_TRASH: &str = "FILES_IN_TRASH";
    pub const NOT_IN_TRASH: &str = "FILES_NOT_IN_TRASH";
    pub const QUOTA_EXCEEDED: &str = "FILES_QUOTA_EXCEEDED";
    pub const TOO_LARGE: &str = "FILES_TOO_LARGE";
    pub const IF_MATCH_REQUIRED: &str = "FILES_IF_MATCH_REQUIRED";
    pub const CONFLICT: &str = "FILES_CONFLICT";
    pub const UPLOAD_FAILED: &str = "FILES_UPLOAD_FAILED";
    pub const TOO_MANY_UPLOADS: &str = "FILES_TOO_MANY_UPLOADS";
    pub const IMAGE_UNSUPPORTED: &str = "FILES_IMAGE_UNSUPPORTED";
    pub const IMAGE_TOO_LARGE: &str = "FILES_IMAGE_TOO_LARGE";
    pub const IMAGE_BAD_OPS: &str = "FILES_IMAGE_BAD_OPS";
    pub const IMAGE_FAILED: &str = "FILES_IMAGE_FAILED";
    pub const NO_THUMBNAIL: &str = "FILES_NO_THUMBNAIL";
    pub const IMAGE_UNAVAILABLE: &str = "FILES_IMAGE_UNAVAILABLE";
    /// `FILES_DIR` is set but the user's files are not there (left in
    /// `DATA_DIR`, or the share missing): Files is refused until an
    /// administrator fixes it (the log says how).
    pub const STORAGE_UNAVAILABLE: &str = "FILES_STORAGE_UNAVAILABLE";
}

/// An error with its code, so a `detail` (a name, a path) can be added.
pub(crate) fn status(status: StatusCode, code: &'static str, message: impl Into<String>) -> AppError {
    AppError::Status { status, code, message: message.into() }.with_code(code)
}

/// A JSON body that may be left out (or empty).
fn optional_json<T: serde::de::DeserializeOwned + Default>(body: &[u8]) -> Result<T, AppError> {
    if body.iter().all(u8::is_ascii_whitespace) {
        return Ok(T::default());
    }
    serde_json::from_slice(body).map_err(|e| AppError::BadRequest(format!("Invalid JSON: {e}")))
}

pub(crate) fn files_error(e: FilesError) -> AppError {
    match e {
        FilesError::NotFound => status(StatusCode::NOT_FOUND, codes::NOT_FOUND, "No such file or folder"),
        FilesError::BadName(n) => AppError::BadRequest("This name cannot be used".into()).with_code(codes::BAD_NAME).with_detail(n.detail()),
        FilesError::Exists(name) => status(StatusCode::CONFLICT, codes::NAME_TAKEN, "An item of that name is already there").with_detail(name),
        FilesError::NotAFolder => status(StatusCode::BAD_REQUEST, codes::NOT_A_FOLDER, "Not a folder"),
        FilesError::Cycle => status(StatusCode::BAD_REQUEST, codes::MOVE_INTO_ITSELF, "A folder cannot go into itself"),
        FilesError::Trashed => status(StatusCode::CONFLICT, codes::IN_TRASH, "It is in the trash"),
        FilesError::NotInTrash => status(StatusCode::BAD_REQUEST, codes::NOT_IN_TRASH, "Not in the trash (restore the folder it is in)"),
        FilesError::OverQuota => status(StatusCode::INSUFFICIENT_STORAGE, codes::QUOTA_EXCEEDED, "Your files are at their quota"),
        FilesError::TooLarge => status(StatusCode::PAYLOAD_TOO_LARGE, codes::TOO_LARGE, "The file is too large"),
        FilesError::Db(e) => AppError::InternalError(format!("Files: {e}")),
    }
}

/// One of the user's few upload slots (`store::MAX_UPLOADS`), or 429.
fn upload_slot(store: &Store) -> Result<store::Slot, AppError> {
    store::begin_upload(store).ok_or_else(|| {
        status(StatusCode::TOO_MANY_REQUESTS, codes::TOO_MANY_UPLOADS, format!("At most {} uploads at once", store::MAX_UPLOADS))
    })
}

fn stage_error(e: StageError) -> AppError {
    match e {
        StageError::TooLarge => files_error(FilesError::TooLarge),
        StageError::OverQuota => files_error(FilesError::OverQuota),
        StageError::Body(e) => status(StatusCode::BAD_REQUEST, codes::UPLOAD_FAILED, format!("The upload broke off: {e}")),
        StageError::Io(e) => AppError::InternalError(format!("Files: could not store the upload: {e}")),
    }
}

/// Run `f` on the user's database.
pub(crate) async fn run<T: Send + 'static>(
    services: &AppServices,
    session: &SessionState,
    f: impl FnOnce(&Connection) -> fdb::R<T> + Send + 'static,
) -> Result<T, AppError> {
    crate::db::pool::with_user_db(&services.db_pool_manager, &session.user_hash, move |c| Ok(f(c)))
        .await
        .map_err(AppError::InternalError)?
        .map_err(files_error)
}

/// What a user is told when their files are not where `FILES_DIR` says
/// (the paths and what to do are in the server's log).
const STORAGE_MESSAGE: &str =
    "Your files are not available right now: the server's file storage needs an administrator's attention. Nothing has been deleted.";

pub(crate) fn storage_unavailable() -> AppError {
    status(StatusCode::SERVICE_UNAVAILABLE, codes::STORAGE_UNAVAILABLE, STORAGE_MESSAGE)
}

pub(crate) async fn store_for(services: &AppServices, session: &SessionState) -> Result<Store, AppError> {
    if services.db_pool_manager.gate().is_deleted(&session.user_hash) {
        return Err(AppError::NotFound("This user's data is being removed".into()));
    }
    let store = Store::of(&services.config, &session.user_hash).ok_or_else(|| AppError::BadRequest("Not a user".into()))?;
    // Also for what reaches the handlers without the guard (agents' tools).
    crate::files::check_placement(&services.config, &services.db_pool_manager, &session.user_hash)
        .await
        .map_err(|_| storage_unavailable())?;
    Ok(store)
}

/// The user's quota in bytes (`None`: no limit).
pub(crate) async fn quota(services: &AppServices, session: &SessionState) -> Result<Option<u64>, AppError> {
    let hash = session.user_hash.clone();
    let mb = crate::db::server::with_server_db(&services.server_db, move |c| crate::db::server::files_quota_for_hash(c, &hash))
        .await
        .map_err(AppError::InternalError)?;
    Ok(crate::files::quota_bytes(&services.config, mb))
}

pub(crate) async fn publish(services: &AppServices, session: &SessionState, folders: Vec<i64>, ids: Vec<i64>) {
    let mut folders = folders;
    folders.sort_unstable();
    folders.dedup();
    services.event_bus.publish(&session.user_hash, MailEvent::FilesChanged { folders, ids }).await;
    crate::files::text::changed(&session.user_hash);
}

fn folder_of(f: &FileRow) -> i64 {
    f.parent_id.unwrap_or(0)
}

/// 404 `FILES_DISABLED`: for what takes from Files outside its routes (a note's attachment).
pub(crate) fn disabled() -> AppError {
    status(StatusCode::NOT_FOUND, codes::DISABLED, "Files are not enabled on this server")
}

/// 404 `FILES_DISABLED` for every Files route unless `FILES_ENABLED`; 503
/// `FILES_STORAGE_UNAVAILABLE` while the user's files are not where
/// `FILES_DIR` says, or it is not this `DATA_DIR`'s
/// ([`crate::files::check_placement`]), so Files is never
/// shown without its contents nor written to the wrong place.
pub async fn guard(req: Request, next: Next) -> Response {
    let Some(config) = req.extensions().get::<Arc<AppConfig>>().filter(|c| c.files_enabled).cloned() else {
        return status(StatusCode::NOT_FOUND, codes::DISABLED, "Files are not enabled on this server").into_response();
    };
    if let (Some(session), Some(pools)) = (req.extensions().get::<SessionState>(), req.extensions().get::<Arc<crate::db::pool::DbPoolManager>>())
        && crate::files::check_placement(&config, pools, &session.user_hash).await.is_err()
    {
        return storage_unavailable().into_response();
    }
    next.run(req).await
}

pub(crate) fn parse_id(raw: &str) -> Result<i64, AppError> {
    raw.parse::<i64>().ok().filter(|id| *id > 0).ok_or_else(|| files_error(FilesError::NotFound))
}

// ---------------------------------------------------------------------------
// Wire types
// ---------------------------------------------------------------------------

/// A mail attachment a file was saved from.
#[derive(Debug, Clone, Serialize, PartialEq)]
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts-export", ts(export))]
pub struct FileSourceMessage {
    /// The folder's id for this session (as the message routes take it).
    pub folder_id: String,
    pub uid: u32,
    pub attachment_id: String,
}

/// The chat message a file was saved from.
#[derive(Debug, Clone, Serialize, PartialEq)]
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts-export", ts(export))]
pub struct FileSourceChat {
    /// `main` or `external`.
    pub account: String,
    pub room_id: String,
    pub event_id: String,
}

/// A file or folder of My files.
#[derive(Debug, Clone, Serialize)]
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts-export", ts(export))]
pub struct FileEntry {
    pub id: i64,
    /// `null`: at the top of My files.
    pub parent_id: Option<i64>,
    pub name: String,
    /// `file` or `folder`.
    pub kind: String,
    /// `docs`, `sheets`, `slides`, `pdf`, `images`, `other`, or `folder`.
    pub file_type: String,
    /// The current version's bytes (0 for a folder).
    pub size: i64,
    pub mime: String,
    /// Seconds since the epoch.
    pub created_at: i64,
    pub modified_at: i64,
    pub trashed_at: Option<i64>,
    /// Changes with each new current version; send it back as `If-Match`.
    pub etag: String,
    pub version_id: Option<i64>,
    /// `upload`, `attachment`, `chat`, `editor`, `import`.
    pub source: String,
    /// For `attachment`: the message it came from.
    pub source_message: Option<FileSourceMessage>,
    /// For `chat`: the chat message it came from.
    pub source_chat: Option<FileSourceChat>,
    pub tags: Vec<MessageTag>,
    /// The folders it is in (`Projects/Specs`), in search results.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub path: Option<String>,
    /// In search results that matched the file's text: plain text around
    /// the match (from the file: not HTML).
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub snippet: Option<String>,
    /// `[start, end)` of the matched words in `snippet`, in UTF-16 code
    /// units.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub snippet_highlights: Option<Vec<[u32; 2]>>,
}

/// `chat:<account>/<room>/<event>` (room IDs hold no `/`; an event ID may).
fn chat_source_parts(source: &str) -> Option<FileSourceChat> {
    let rest = source.strip_prefix("chat:")?;
    let mut parts = rest.splitn(3, '/');
    let (account, room, event) = (parts.next()?, parts.next()?, parts.next()?);
    (!account.is_empty() && !room.is_empty() && !event.is_empty())
        .then(|| FileSourceChat { account: account.to_string(), room_id: room.to_string(), event_id: event.to_string() })
}

fn source_parts(source: &str, cipher: &FolderCipher) -> (String, Option<FileSourceMessage>) {
    let (kind, rest) = source.split_once(':').unwrap_or((source, ""));
    if kind != "attachment" {
        return (kind.to_string(), None);
    }
    // attachment:<folder>/<uid>/<part>; the folder may hold `/`.
    let mut parts = rest.rsplitn(3, '/');
    let (part, uid, folder) = (parts.next(), parts.next().and_then(|u| u.parse().ok()), parts.next());
    let message = match (folder, uid, part) {
        (Some(folder), Some(uid), Some(part)) => {
            Some(FileSourceMessage { folder_id: cipher.encrypt(folder).as_str().to_string(), uid, attachment_id: part.to_string() })
        }
        _ => None,
    };
    (kind.to_string(), message)
}

fn entry(f: FileRow, tags: Vec<MessageTag>, cipher: &FolderCipher) -> FileEntry {
    let (source, source_message) = source_parts(&f.source, cipher);
    let source_chat = chat_source_parts(&f.source);
    let file_type = if f.is_folder() { "folder" } else { kinds::kind_of(&f.name, &f.mime) };
    FileEntry {
        id: f.id,
        parent_id: f.parent_id,
        file_type: file_type.to_string(),
        name: f.name,
        kind: f.kind,
        size: f.size,
        mime: f.mime,
        created_at: f.created_at,
        modified_at: f.modified_at,
        trashed_at: f.trashed_at,
        etag: f.etag,
        version_id: f.current_version_id,
        source,
        source_message,
        source_chat,
        tags,
        path: None,
        snippet: None,
        snippet_highlights: None,
    }
}

fn cipher(session: &SessionState) -> FolderCipher {
    FolderCipher::new(&session.folder_key)
}

/// Rows with their tags, as entries.
fn entries(conn: &Connection, rows: Vec<FileRow>, cipher: &FolderCipher) -> fdb::R<Vec<FileEntry>> {
    let mut tags = fdb::tags_of(conn, &rows.iter().map(|f| f.id).collect::<Vec<_>>())?;
    Ok(rows.into_iter().map(|f| { let t = tags.remove(&f.id).unwrap_or_default(); entry(f, t, cipher) }).collect())
}

fn one(conn: &Connection, f: FileRow, cipher: &FolderCipher) -> fdb::R<FileEntry> {
    Ok(entries(conn, vec![f], cipher)?.remove(0))
}

/// A folder on the way to an item.
#[derive(Debug, Clone, Serialize)]
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts-export", ts(export))]
pub struct FileCrumb {
    pub id: i64,
    pub name: String,
}

#[derive(Debug, Serialize)]
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts-export", ts(export))]
pub struct FileListResponse {
    /// The folder listed; `null` for the top of My files.
    pub folder: Option<FileEntry>,
    /// Its folders from the top (itself last); empty at the top.
    pub path: Vec<FileCrumb>,
    /// Folders first, then files, in the order asked for.
    pub items: Vec<FileEntry>,
    pub total: i64,
}

#[derive(Debug, Serialize)]
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts-export", ts(export))]
pub struct FileDetailResponse {
    pub file: FileEntry,
    pub path: Vec<FileCrumb>,
}

#[derive(Debug, Serialize)]
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts-export", ts(export))]
pub struct FileItemsResponse {
    pub items: Vec<FileEntry>,
    pub total: i64,
}

#[derive(Debug, Serialize)]
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts-export", ts(export))]
pub struct FileUploadResponse {
    /// The files written (new ones, or existing ones with a new version).
    pub files: Vec<FileEntry>,
    /// Folders made for the paths (`path` and `folder` fields).
    pub folders: Vec<FileEntry>,
}

#[derive(Debug, Serialize)]
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts-export", ts(export))]
pub struct FileVersionEntry {
    pub id: i64,
    pub size: i64,
    pub created_at: i64,
    /// `web`, `android`, `mcp:<token>`, `webdav`, `import`.
    pub created_by: String,
    pub note: Option<String>,
    pub pinned: bool,
    /// Saved from an older version than the current one: kept, not current.
    pub conflict: bool,
    pub current: bool,
    pub base_version_id: Option<i64>,
}

fn version_entry(v: VersionRow, current: Option<i64>) -> FileVersionEntry {
    FileVersionEntry {
        current: Some(v.id) == current,
        id: v.id,
        size: v.size,
        created_at: v.created_at,
        created_by: v.created_by,
        note: v.note,
        pinned: v.pinned,
        conflict: v.conflict,
        base_version_id: v.base_version_id,
    }
}

#[derive(Debug, Serialize)]
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts-export", ts(export))]
pub struct FileVersionsResponse {
    pub versions: Vec<FileVersionEntry>,
}

#[derive(Debug, Serialize, PartialEq)]
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts-export", ts(export))]
pub struct FilesUsage {
    /// Bytes stored: every version and the trash, the same bytes once.
    pub used_bytes: u64,
    /// `null`: no limit.
    pub quota_bytes: Option<u64>,
    /// The largest single file.
    pub max_upload_bytes: u64,
    /// Bytes only the trash keeps.
    pub trash_bytes: u64,
    pub files: u64,
    pub folders: u64,
    pub versions: u64,
}

/// A 412 for a save based on an older version: the save is kept as a
/// conflict version, the current one is untouched.
#[derive(Debug, Serialize)]
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts-export", ts(export))]
pub struct FileConflictResponse {
    pub error: FileConflictError,
    /// The current version's etag.
    pub etag: String,
    pub file: FileEntry,
    /// The save, kept as a version marked `conflict` (`null` without a body).
    pub conflict_version_id: Option<i64>,
}

#[derive(Debug, Serialize)]
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts-export", ts(export))]
pub struct FileConflictError {
    pub code: String,
    pub message: String,
    pub status: u16,
    pub detail: Option<String>,
}

// ---------------------------------------------------------------------------
// Listing and details
// ---------------------------------------------------------------------------

#[derive(Debug, Deserialize, Default)]
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts-export", ts(export))]
pub struct FileListQuery {
    /// A folder's id; none for the top of My files.
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub parent: Option<i64>,
    /// `name` (default), `modified`, `size`, `type`.
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub sort: Option<String>,
    /// `asc` (default) or `desc`.
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub order: Option<String>,
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub offset: Option<u32>,
    /// Default 200, at most 500.
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub limit: Option<u32>,
}

fn crumbs(path: Vec<FileRow>) -> Vec<FileCrumb> {
    path.into_iter().map(|f| FileCrumb { id: f.id, name: f.name }).collect()
}

/// `GET /api/files?parent=&sort=&order=&offset=&limit=`
pub async fn list(Extension(session): Extension<SessionState>, services: AppServices, Query(q): Query<FileListQuery>) -> Result<Response, AppError> {
    let sort = fdb::Sort::parse(q.sort.as_deref()).ok_or_else(|| AppError::BadRequest("sort is name, modified, size or type".into()))?;
    let desc = match q.order.as_deref() {
        None | Some("asc") => false,
        Some("desc") => true,
        Some(_) => return Err(AppError::BadRequest("order is asc or desc".into())),
    };
    let cipher = cipher(&session);
    let (offset, limit) = (q.offset.unwrap_or(0), q.limit.unwrap_or(200).clamp(1, MAX_LIMIT));
    let resp = run(&services, &session, move |c| {
        let parent = fdb::live_folder(c, q.parent)?;
        let (folder, path) = match parent {
            Some(id) => {
                let path = fdb::path_of(c, id)?;
                (Some(one(c, fdb::get(c, id)?, &cipher)?), crumbs(path))
            }
            None => (None, Vec::new()),
        };
        let (rows, total) = fdb::list_children(c, parent, sort, desc, offset, limit)?;
        Ok(FileListResponse { folder, path, items: entries(c, rows, &cipher)?, total })
    })
    .await?;
    Ok(Json(resp).into_response())
}

/// `GET /api/files/{id}`
pub async fn get(Extension(session): Extension<SessionState>, services: AppServices, Path(id): Path<String>) -> Result<Response, AppError> {
    let id = parse_id(&id)?;
    let cipher = cipher(&session);
    let resp = run(&services, &session, move |c| {
        let f = fdb::get(c, id)?;
        let mut path = fdb::path_of(c, id)?;
        path.pop();
        Ok(FileDetailResponse { file: one(c, f, &cipher)?, path: crumbs(path) })
    })
    .await?;
    Ok(Json(resp).into_response())
}

/// `GET /api/files/trash`: what the user put in the trash, newest first.
pub async fn trash_list(Extension(session): Extension<SessionState>, services: AppServices) -> Result<Response, AppError> {
    let cipher = cipher(&session);
    let resp = run(&services, &session, move |c| {
        let rows = fdb::list_trash(c)?;
        let total = rows.len() as i64;
        Ok(FileItemsResponse { items: entries(c, rows, &cipher)?, total })
    })
    .await?;
    Ok(Json(resp).into_response())
}

/// `GET /api/files/usage`
pub async fn usage(Extension(session): Extension<SessionState>, services: AppServices) -> Result<Response, AppError> {
    let quota = quota(&services, &session).await?;
    let u = run(&services, &session, fdb::usage).await?;
    Ok(Json(usage_of(&services.config, u, quota)).into_response())
}

fn usage_of(config: &AppConfig, u: fdb::Usage, quota: Option<u64>) -> FilesUsage {
    FilesUsage {
        used_bytes: u.used,
        quota_bytes: quota,
        max_upload_bytes: crate::files::max_upload_bytes(config),
        trash_bytes: u.trash,
        files: u.files,
        folders: u.folders,
        versions: u.versions,
    }
}

/// The user's Files use for Settings → Status; `None` when Files are off
/// or the database cannot be read.
pub async fn status_usage(config: &AppConfig, server_db: &crate::db::server::ServerDb, pools: &crate::db::pool::DbPoolManager, user_hash: &str) -> Option<FilesUsage> {
    if !config.files_enabled {
        return None;
    }
    let hash = user_hash.to_string();
    let mb = crate::db::server::with_server_db(server_db, move |c| crate::db::server::files_quota_for_hash(c, &hash)).await.ok()?;
    let u = crate::db::pool::with_user_db(pools, user_hash, |c| fdb::usage(c).map_err(|e| format!("{e:?}"))).await.ok()?;
    Some(usage_of(config, u, crate::files::quota_bytes(config, mb)))
}

// ---------------------------------------------------------------------------
// Search
// ---------------------------------------------------------------------------

#[derive(Debug, Deserialize, Default)]
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts-export", ts(export))]
pub struct FileSearchQuery {
    /// The query (see `crate::files::query`); `in:trash` searches the trash.
    pub q: String,
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub offset: Option<u32>,
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub limit: Option<u32>,
}

/// The folder path of each row (lower case, `/`-separated, empty at the top).
pub(crate) fn paths(rows: &[FileRow]) -> HashMap<i64, String> {
    let by_id: HashMap<i64, &FileRow> = rows.iter().map(|f| (f.id, f)).collect();
    let mut out = HashMap::new();
    for f in rows {
        let mut parts = Vec::new();
        let mut up = f.parent_id;
        while let Some(p) = up.and_then(|id| by_id.get(&id)) {
            if parts.len() > 4096 {
                break;
            }
            parts.push(p.name.as_str());
            up = p.parent_id;
        }
        parts.reverse();
        out.insert(f.id, parts.join("/"));
    }
    out
}

/// Most text matches looked at per search.
const MAX_TEXT_HITS: usize = 1000;
/// Longest snippet of a file's text, in characters.
const SNIPPET_CHARS: usize = 200;

/// What the Files index found for a query: score per file id, for the whole
/// query and (with both free text and `content:`) for `content:` alone.
#[derive(Default)]
struct TextHits {
    all: HashMap<i64, f32>,
    content_only: HashMap<i64, f32>,
}

/// Ask the user's Files index (none yet: nothing found there).
async fn text_hits(services: &AppServices, user: &str, parsed: &query::FileQuery) -> TextHits {
    if parsed.trash || !parsed.has_text() || !services.search_engine.has_files_index(user) {
        return TextHits::default();
    }
    let (engine, user, words, content) = (services.search_engine.clone(), user.to_string(), parsed.words.clone(), parsed.content_words.clone());
    let found = tokio::task::spawn_blocking(move || -> Result<TextHits, String> {
        let ix = engine.open_files_index(&user)?;
        let all = ix.search(&words, &content, MAX_TEXT_HITS)?.into_iter().collect();
        let content_only = if !words.is_empty() && !content.is_empty() { ix.search(&[], &content, MAX_TEXT_HITS)?.into_iter().collect() } else { HashMap::new() };
        Ok(TextHits { all, content_only })
    })
    .await;
    match found {
        Ok(Ok(hits)) => hits,
        Ok(Err(e)) => {
            tracing::warn!(error = %e, "Files search: the text index could not be searched; names only");
            TextHits::default()
        }
        Err(_) => TextHits::default(),
    }
}

/// How a file matched: a name match first (newest first, as without
/// text), then text matches, best first.
#[derive(Clone, Copy, PartialEq, PartialOrd)]
enum Rank {
    Name,
    Text(f32),
}

/// How `f` matches `parsed` (with the index's `hits`), if it does.
fn rank(parsed: &query::FileQuery, hits: &TextHits, f: &FileRow) -> Option<Rank> {
    let name_hit = parsed.name_has_words(&f.name);
    let text = hits.all.get(&f.id).copied();
    if parsed.content_words.is_empty() {
        return if name_hit { Some(Rank::Name) } else { text.map(Rank::Text) };
    }
    // `content:` words must be in the text; free words in the name or text.
    if name_hit && (parsed.words.is_empty() || hits.content_only.contains_key(&f.id)) {
        return match (parsed.words.is_empty(), text) {
            (true, Some(score)) => Some(Rank::Text(score)),
            (true, None) => None,
            (false, _) => Some(Rank::Name),
        };
    }
    text.map(Rank::Text)
}

/// A snippet of each text-matched file's text with the query's words
/// highlighted (plain text, from untrusted files; ranges in UTF-16 units).
async fn add_snippets(services: &AppServices, user: &str, parsed: &query::FileQuery, items: &mut [FileEntry], text_matched: &HashSet<i64>) {
    let ids: Vec<i64> = items.iter().map(|f| f.id).filter(|id| text_matched.contains(id)).collect();
    if ids.is_empty() {
        return;
    }
    let (engine, user) = (services.search_engine.clone(), user.to_string());
    let texts = tokio::task::spawn_blocking(move || engine.open_files_index(&user).map(|ix| ix.texts(&ids))).await;
    let Ok(Ok(texts)) = texts else { return };
    let words: Vec<String> = parsed.words.iter().chain(&parsed.content_words).cloned().collect();
    let highlighter = Highlighter::parse(&words.join(" "));
    for item in items.iter_mut() {
        let Some(text) = texts.get(&item.id) else { continue };
        if let Some(snippet) = highlighter.fragment(Target::AttachmentText, text, SNIPPET_CHARS) {
            item.snippet_highlights = Some(highlighter.ranges(Target::AttachmentText, &snippet));
            item.snippet = Some(snippet);
        }
    }
}

/// `GET /api/files/search?q=&offset=&limit=`: My files (or the trash with
/// `in:trash`). Free text matches names and the files' text (see
/// `crate::search::files`): name matches first, newest change first, then
/// text matches, best first, each with a snippet of the text. Without free
/// text, newest change first.
pub async fn search(Extension(session): Extension<SessionState>, services: AppServices, Query(q): Query<FileSearchQuery>) -> Result<Response, AppError> {
    let parsed = query::parse(&q.q);
    let cipher = cipher(&session);
    let (offset, limit) = (q.offset.unwrap_or(0) as usize, q.limit.unwrap_or(100).clamp(1, MAX_LIMIT) as usize);
    let hits = text_hits(&services, &session.user_hash, &parsed).await;
    let p = parsed.clone();
    let (mut resp, text_matched) = run(&services, &session, move |c| {
        let parsed = p;
        let rows = fdb::all(c)?;
        let paths = paths(&rows);
        let mut tags = fdb::all_tags(c)?;
        let mut found: Vec<(Rank, FileRow)> = rows
            .into_iter()
            // In the trash, as its list: what was deleted, not what is inside
            // a deleted folder (that comes back with its folder).
            .filter(|f| if parsed.trash { f.trashed_by == Some(f.id) } else { f.trashed_at.is_none() })
            .filter(|f| {
                let path = paths.get(&f.id).map(|p| p.to_lowercase()).unwrap_or_default();
                parsed.matches_filters(&query::Candidate {
                    name: &f.name,
                    mime: &f.mime,
                    size: f.size.max(0) as u64,
                    time: f.modified_at,
                    folder: f.is_folder(),
                    path: &path,
                    tags: tags.get(&f.id).map(Vec::as_slice).unwrap_or_default(),
                    from: None,
                })
            })
            .filter_map(|f| rank(&parsed, &hits, &f).map(|r| (r, f)))
            .collect();
        found.sort_by(|(ra, a), (rb, b)| match (ra, rb) {
            (Rank::Name, Rank::Text(_)) => std::cmp::Ordering::Less,
            (Rank::Text(_), Rank::Name) => std::cmp::Ordering::Greater,
            (Rank::Text(x), Rank::Text(y)) if x != y => y.partial_cmp(x).unwrap_or(std::cmp::Ordering::Equal),
            _ => b.modified_at.cmp(&a.modified_at).then(b.id.cmp(&a.id)),
        });
        let total = found.len() as i64;
        let mut text_matched = HashSet::new();
        let items = found
            .into_iter()
            .skip(offset)
            .take(limit)
            .map(|(r, f)| {
                if matches!(r, Rank::Text(_)) || hits.all.contains_key(&f.id) {
                    text_matched.insert(f.id);
                }
                let path = paths.get(&f.id).cloned();
                let t = tags.remove(&f.id).unwrap_or_default();
                FileEntry { path, ..entry(f, t, &cipher) }
            })
            .collect();
        Ok((FileItemsResponse { items, total }, text_matched))
    })
    .await?;
    add_snippets(&services, &session.user_hash, &parsed, &mut resp.items, &text_matched).await;
    Ok(Json(resp).into_response())
}

// ---------------------------------------------------------------------------
// Folders, rename, move, trash
// ---------------------------------------------------------------------------

#[derive(Debug, Deserialize)]
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts-export", ts(export))]
pub struct CreateFolderBody {
    /// `null` or absent: at the top of My files.
    #[serde(default)]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub parent_id: Option<i64>,
    pub name: String,
}

/// `POST /api/files/folders`
pub async fn create_folder(Extension(session): Extension<SessionState>, services: AppServices, Json(body): Json<CreateFolderBody>) -> Result<Response, AppError> {
    let cipher = cipher(&session);
    let now = crate::files::now();
    let f = run(&services, &session, move |c| {
        let f = fdb::create_folder(c, body.parent_id, &body.name, now)?;
        one(c, f, &cipher)
    })
    .await?;
    publish(&services, &session, vec![f.parent_id.unwrap_or(0)], vec![f.id]).await;
    Ok((StatusCode::CREATED, Json(f)).into_response())
}

/// `parent_id` absent (no move), `null` (to the top) or an id.
fn double_option<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Option<Option<i64>>, D::Error> {
    Ok(Some(Option::<i64>::deserialize(d)?))
}

#[derive(Debug, Deserialize)]
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts-export", ts(export))]
pub struct PatchFileBody {
    /// A new name.
    #[serde(default)]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub name: Option<String>,
    /// Move: a folder's id, or `null` for the top of My files. Absent: stays.
    #[serde(default, deserialize_with = "double_option")]
    #[cfg_attr(feature = "ts-export", ts(optional, type = "number | null"))]
    pub parent_id: Option<Option<i64>>,
}

/// `PATCH /api/files/{id}`: rename and/or move.
pub async fn patch(Extension(session): Extension<SessionState>, services: AppServices, Path(id): Path<String>, Json(body): Json<PatchFileBody>) -> Result<Response, AppError> {
    let id = parse_id(&id)?;
    let cipher = cipher(&session);
    let now = crate::files::now();
    let (before, f) = run(&services, &session, move |c| {
        let before = fdb::get(c, id)?;
        let f = fdb::rename_move(c, id, body.name.as_deref(), body.parent_id, now)?;
        Ok((before, one(c, f, &cipher)?))
    })
    .await?;
    publish(&services, &session, vec![folder_of(&before), f.parent_id.unwrap_or(0)], vec![id]).await;
    Ok(Json(f).into_response())
}

/// `DELETE /api/files/{id}`: into the trash (with what is inside).
pub async fn delete(Extension(session): Extension<SessionState>, services: AppServices, Path(id): Path<String>) -> Result<Response, AppError> {
    let id = parse_id(&id)?;
    let cipher = cipher(&session);
    let now = crate::files::now();
    let f = run(&services, &session, move |c| { let f = fdb::trash(c, id, now)?; one(c, f, &cipher) }).await?;
    publish(&services, &session, vec![f.parent_id.unwrap_or(0), TRASH], vec![id]).await;
    Ok(Json(f).into_response())
}

/// `POST /api/files/{id}/restore`: out of the trash.
pub async fn restore(Extension(session): Extension<SessionState>, services: AppServices, Path(id): Path<String>) -> Result<Response, AppError> {
    let id = parse_id(&id)?;
    let cipher = cipher(&session);
    let now = crate::files::now();
    let f = run(&services, &session, move |c| { let f = fdb::restore(c, id, now)?; one(c, f, &cipher) }).await?;
    publish(&services, &session, vec![f.parent_id.unwrap_or(0), TRASH], vec![id]).await;
    Ok(Json(f).into_response())
}

#[derive(Debug, Deserialize, Default)]
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts-export", ts(export))]
pub struct EmptyTrashBody {
    /// Only these items (each must be in the trash); absent: everything.
    #[serde(default)]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub ids: Option<Vec<i64>>,
}

/// Remove rows and then the blobs no one uses, under the user's lock.
async fn removing<T: Send + 'static>(
    services: &AppServices,
    session: &SessionState,
    f: impl FnOnce(&Connection) -> fdb::R<(T, Vec<String>)> + Send + 'static,
) -> Result<T, AppError> {
    let store = store_for(services, session).await?;
    let lock = store::lock(&session.user_hash);
    let _held = lock.lock().await;
    let (out, gone) = run(services, session, f).await?;
    tokio::task::spawn_blocking(move || store::remove_blobs(&store, &gone)).await.map_err(|e| AppError::InternalError(e.to_string()))?;
    Ok(out)
}

/// `POST /api/files/trash/empty` (body optional): delete for good.
pub async fn empty_trash(Extension(session): Extension<SessionState>, services: AppServices, body: axum::body::Bytes) -> Result<Response, AppError> {
    let only = optional_json::<EmptyTrashBody>(&body)?.ids;
    let removed = removing(&services, &session, move |c| {
        let before = fdb::list_trash(c)?.len();
        let gone = fdb::empty_trash(c, only.as_deref())?;
        let after = fdb::list_trash(c)?.len();
        Ok((before - after, gone))
    })
    .await?;
    publish(&services, &session, vec![TRASH], Vec::new()).await;
    Ok(Json(serde_json::json!({ "removed": removed })).into_response())
}

// ---------------------------------------------------------------------------
// Tags
// ---------------------------------------------------------------------------

async fn tag(session: SessionState, services: AppServices, id: String, tag_id: String, on: bool) -> Result<Response, AppError> {
    let id = parse_id(&id)?;
    let cipher = cipher(&session);
    let f = run(&services, &session, move |c| {
        fdb::set_tag(c, id, &tag_id, on)?;
        one(c, fdb::get(c, id)?, &cipher)
    })
    .await?;
    publish(&services, &session, vec![f.parent_id.unwrap_or(0)], vec![id]).await;
    Ok(Json(f).into_response())
}

/// `PUT /api/files/{id}/tags/{tag_id}`
pub async fn add_tag(Extension(session): Extension<SessionState>, services: AppServices, Path((id, tag_id)): Path<(String, String)>) -> Result<Response, AppError> {
    tag(session, services, id, tag_id, true).await
}

/// `DELETE /api/files/{id}/tags/{tag_id}`
pub async fn remove_tag(Extension(session): Extension<SessionState>, services: AppServices, Path((id, tag_id)): Path<(String, String)>) -> Result<Response, AppError> {
    tag(session, services, id, tag_id, false).await
}

// ---------------------------------------------------------------------------
// Versions
// ---------------------------------------------------------------------------

/// `GET /api/files/{id}/versions`: newest first.
pub async fn versions(Extension(session): Extension<SessionState>, services: AppServices, Path(id): Path<String>) -> Result<Response, AppError> {
    let id = parse_id(&id)?;
    let resp = run(&services, &session, move |c| {
        let f = fdb::get(c, id)?;
        let versions = fdb::versions(c, id)?.into_iter().map(|v| version_entry(v, f.current_version_id)).collect();
        Ok(FileVersionsResponse { versions })
    })
    .await?;
    Ok(Json(resp).into_response())
}

fn parse_ids(id: &str, v: &str) -> Result<(i64, i64), AppError> {
    Ok((parse_id(id)?, parse_id(v)?))
}

/// `POST /api/files/{id}/versions/{v}/restore`: that version's bytes become
/// a new current version.
pub async fn restore_version(Extension(session): Extension<SessionState>, services: AppServices, Path((id, v)): Path<(String, String)>) -> Result<Response, AppError> {
    let (id, v) = parse_ids(&id, &v)?;
    let cipher = cipher(&session);
    let now = crate::files::now();
    let f = run(&services, &session, move |c| { let f = fdb::restore_version(c, id, v, "web", now)?; one(c, f, &cipher) }).await?;
    publish(&services, &session, vec![f.parent_id.unwrap_or(0)], vec![id]).await;
    Ok(Json(f).into_response())
}

#[derive(Debug, Deserialize)]
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts-export", ts(export))]
pub struct PinVersionBody {
    pub pinned: bool,
}

/// `PUT /api/files/{id}/versions/{v}/pin`: kept whatever its age.
pub async fn pin_version(
    Extension(session): Extension<SessionState>,
    services: AppServices,
    Path((id, v)): Path<(String, String)>,
    Json(body): Json<PinVersionBody>,
) -> Result<Response, AppError> {
    let (id, v) = parse_ids(&id, &v)?;
    let resp = run(&services, &session, move |c| {
        let f = fdb::get_live(c, id)?;
        Ok(version_entry(fdb::pin_version(c, id, v, body.pinned)?, f.current_version_id))
    })
    .await?;
    Ok(Json(resp).into_response())
}

// ---------------------------------------------------------------------------
// Content
// ---------------------------------------------------------------------------

#[derive(Debug, Deserialize, Default)]
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts-export", ts(export))]
pub struct FileContentQuery {
    /// An older version's id; absent: the current one.
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub version: Option<i64>,
}

fn quoted(etag: &str) -> Option<HeaderValue> {
    HeaderValue::from_str(&format!("\"{etag}\"")).ok()
}

/// Whether an `If-None-Match` (`weak`: `W/` tags count, `*` matches) or an
/// `If-Range` (strong only) header names `etag`.
pub(crate) fn etag_listed(header: &str, etag: &str, weak: bool) -> bool {
    header.split(',').map(str::trim).any(|t| {
        if weak && t == "*" {
            return true;
        }
        let t = match t.strip_prefix("W/") {
            Some(rest) if weak => rest,
            Some(_) => return false,
            None => t,
        };
        t.strip_prefix('"').and_then(|t| t.strip_suffix('"')) == Some(etag)
    })
}

/// `GET /api/files/{id}/content[?version=]`: the bytes, always as a
/// download (`attachment`, `nosniff`, sandboxed), with `Range` support.
pub async fn content(
    Extension(session): Extension<SessionState>,
    services: AppServices,
    Path(id): Path<String>,
    Query(q): Query<FileContentQuery>,
    headers: HeaderMap,
) -> Result<Response, AppError> {
    let id = parse_id(&id)?;
    let (f, v) = run(&services, &session, move |c| {
        let f = fdb::get(c, id)?;
        let vid = q.version.or(f.current_version_id).ok_or(FilesError::NotFound)?;
        Ok((f.clone(), fdb::version(c, id, vid)?))
    })
    .await?;
    let store = store_for(&services, &session).await?;
    let path = store.blob_path(&v.sha256);
    let etag = if Some(v.id) == f.current_version_id { f.etag.clone() } else { fdb::etag_for(v.id, &v.sha256) };

    // The conditionals go by the version's ETag, never by the blob's
    // mtime: a restored (or deduplicated) older version has an older blob.
    if let Some(inm) = headers.get(header::IF_NONE_MATCH).and_then(|v| v.to_str().ok())
        && etag_listed(inm, &etag, true)
    {
        let mut res = StatusCode::NOT_MODIFIED.into_response();
        let h = res.headers_mut();
        if let Some(e) = quoted(&etag) {
            h.insert(header::ETAG, e);
        }
        h.insert(header::CACHE_CONTROL, HeaderValue::from_static("private, no-cache"));
        return Ok(res);
    }
    // A range only of the same version (If-Range with a date never
    // matches: there is no Last-Modified); otherwise all of it.
    let range_ok = match headers.get(header::IF_RANGE).and_then(|v| v.to_str().ok()) {
        Some(ir) => ir.trim().starts_with('"') && etag_listed(ir, &etag, false),
        None => true,
    };
    let range = headers.get(header::RANGE).filter(|_| range_ok);
    let mut res = blob_response(&path, &f, range, "attachment").await?;
    let h = res.headers_mut();
    if let Some(e) = quoted(&etag) {
        h.insert(header::ETAG, e);
    }
    h.insert(header::CACHE_CONTROL, HeaderValue::from_static("private, no-cache"));
    Ok(res)
}

/// A blob of the store as the file `f`: its type (octet-stream when it has
/// none a header can carry), `disposition` (`attachment`, or `inline` only
/// for what [`crate::files::sharing::inline_picture`] lets through) with its
/// name, `nosniff` and the sandboxing CSP; the part `range` asks for, when
/// given. No `Last-Modified` (a restored version has an older blob).
pub(crate) async fn blob_response(path: &std::path::Path, f: &FileRow, range: Option<&HeaderValue>, disposition: &str) -> Result<Response, AppError> {
    let mut req = Request::builder().method("GET").uri("/");
    if let Some(range) = range {
        req = req.header(header::RANGE, range);
    }
    let req = req.body(Body::empty()).map_err(|e| AppError::InternalError(e.to_string()))?;
    let res = tower::ServiceExt::oneshot(tower_http::services::ServeFile::new(path), req).await.unwrap_or_else(|e| match e {});
    if res.status() == StatusCode::NOT_FOUND {
        tracing::error!(file = f.id, "Files: a version's blob is missing");
        return Err(AppError::InternalError("The file's content is missing".into()));
    }
    let mut res = res.map(Body::new);
    let h = res.headers_mut();
    h.remove(header::LAST_MODIFIED);
    let ct = HeaderValue::from_str(&f.mime).ok().filter(|_| !f.mime.is_empty()).unwrap_or(HeaderValue::from_static("application/octet-stream"));
    h.insert(header::CONTENT_TYPE, ct);
    if let Ok(v) = HeaderValue::from_str(&super::messages::inline_image::disposition(disposition, &f.name)) {
        h.insert(header::CONTENT_DISPOSITION, v);
    }
    super::untrusted::harden(h);
    Ok(res)
}

/// `GET /api/files/{id}/preview.pdf[?version=]`: an office file as PDF for
/// the preview, through the same converter (and cache) as mail
/// attachments (`OFFICE_CONVERTER_URL`, `OFFICE_CLI_URL`, capability `office_preview`).
pub async fn preview_pdf(
    Extension(session): Extension<SessionState>,
    services: AppServices,
    Path(id): Path<String>,
    Query(q): Query<FileContentQuery>,
) -> Result<Response, AppError> {
    use super::messages::office_preview::{busy, converted_pdf, pdf_stem, status as preview_status};
    use crate::office_preview::{looks_like, office_extension};
    let Some(converter) = services.office_preview.clone() else {
        return Err(AppError::NotFound("Office previews are not enabled on this server".into()));
    };
    let id = parse_id(&id)?;
    let (f, v) = run(&services, &session, move |c| {
        let f = fdb::get(c, id)?;
        let vid = q.version.or(f.current_version_id).ok_or(FilesError::NotFound)?;
        Ok((f.clone(), fdb::version(c, id, vid)?))
    })
    .await?;
    let Some(ext) = office_extension(&f.mime, Some(&f.name)).filter(|e| converter.handles(e)) else {
        return Err(preview_status(StatusCode::UNSUPPORTED_MEDIA_TYPE, "PREVIEW_UNSUPPORTED_TYPE", "Not an office document"));
    };
    if v.size <= 0 {
        return Err(preview_status(StatusCode::UNPROCESSABLE_ENTITY, "PREVIEW_UNREADABLE", "The file is empty"));
    }
    if v.size as u64 > converter.max_bytes {
        return Err(preview_status(StatusCode::PAYLOAD_TOO_LARGE, "PREVIEW_TOO_LARGE", "The file is too large to preview"));
    }
    let Some(_slot) = converter.begin(&session.user_hash) else {
        return Ok(busy(StatusCode::TOO_MANY_REQUESTS, "Other previews are still being converted", "5"));
    };
    let store = store_for(&services, &session).await?;
    let data = tokio::fs::read(store.blob_path(&v.sha256)).await.map_err(|e| {
        tracing::error!(file = id, error = %e, "Files: a version's blob could not be read");
        AppError::InternalError("The file's content is missing".into())
    })?;
    // LibreOffice goes by the content, not the name.
    if !looks_like(ext, &data) {
        return Err(preview_status(StatusCode::UNSUPPORTED_MEDIA_TYPE, "PREVIEW_UNSUPPORTED_TYPE", "Not an office document"));
    }
    let stem = Some(pdf_stem(&f.name)).filter(|s| !s.trim().is_empty()).unwrap_or_else(|| format!("file_{id}"));
    converted_pdf(&session, &services.db_pool_manager, &converter, ext, &data, &stem).await
}

/// `GET /api/files/{id}/preview.jpg[?version=]`: a HEIC/HEIF picture as
/// JPEG for the preview (only Safari shows HEIC), converted by the OCR
/// worker (`ocr::render`, capability `heic_preview`). Revalidated by the
/// version's ETag.
pub async fn preview_jpg(
    Extension(session): Extension<SessionState>,
    services: AppServices,
    Path(id): Path<String>,
    Query(q): Query<FileContentQuery>,
    headers: HeaderMap,
) -> Result<Response, AppError> {
    use super::messages::heic_preview::heic_jpeg;
    use super::messages::office_preview::pdf_stem;
    let id = parse_id(&id)?;
    let (f, v) = run(&services, &session, move |c| {
        let f = fdb::get(c, id)?;
        let vid = q.version.or(f.current_version_id).ok_or(FilesError::NotFound)?;
        Ok((f.clone(), fdb::version(c, id, vid)?))
    })
    .await?;
    if f.is_folder() {
        return Err(AppError::NotFound("Not a file".into()));
    }
    let etag = format!("p-{}", v.sha256);
    if let Some(inm) = headers.get(header::IF_NONE_MATCH).and_then(|v| v.to_str().ok())
        && etag_listed(inm, &etag, true)
    {
        let mut res = StatusCode::NOT_MODIFIED.into_response();
        let h = res.headers_mut();
        if let Some(e) = quoted(&etag) {
            h.insert(header::ETAG, e);
        }
        h.insert(header::CACHE_CONTROL, HeaderValue::from_static("private, no-cache"));
        return Ok(res);
    }
    let too_large = || super::messages::office_preview::status(StatusCode::PAYLOAD_TOO_LARGE, "PREVIEW_TOO_LARGE", "The picture is too large to preview");
    let store = store_for(&services, &session).await?;
    let blob = store.blob_path(&v.sha256);
    let missing = |e: std::io::Error| {
        tracing::error!(file = id, error = %e, "Files: a version's blob could not be read");
        AppError::InternalError("The file's content is missing".into())
    };
    // A Photoshop file of any size: only its composite is read (the layers
    // left out), and that must be under the limit.
    let psd = kinds::kind_of(&f.name, &f.mime) == "images" && {
        let mut head = [0u8; 6];
        use std::io::Read;
        std::fs::File::open(&blob).and_then(|mut b| b.read_exact(&mut head)).is_ok() && crate::ocr::render::is_psd(&head)
    };
    let data = if psd {
        crate::files::thumbs::without_layers(crate::files::thumbs::Source::File(&blob)).await.map_err(missing)?.ok_or_else(too_large)?
    } else {
        if v.size as u64 > crate::ocr::render::MAX_BYTES {
            return Err(too_large());
        }
        tokio::fs::read(&blob).await.map_err(missing)?
    };
    let stem = Some(pdf_stem(&f.name)).filter(|s| !s.trim().is_empty()).unwrap_or_else(|| format!("file_{id}"));
    heic_jpeg(&session.user_hash, &data, &stem, quoted(&etag)).await
}

#[derive(Debug, Deserialize, Default)]
pub struct FileThumbQuery {
    /// An older version's id; absent: the current one.
    pub version: Option<i64>,
    /// The file's etag as the list gave it: when it is the current one the
    /// answer may be cached for good (a new version has a new etag).
    pub v: Option<String>,
}

/// 503 `PREVIEW_BUSY` with `Retry-After`: the office converter is busy, a
/// thumbnail may come when asked again (Files and mail attachments).
pub(crate) fn thumb_busy() -> Response {
    super::messages::office_preview::busy(StatusCode::SERVICE_UNAVAILABLE, "The office converter is busy", crate::files::thumbs::BUSY_RETRY_AFTER)
}

/// `GET /api/files/{id}/thumb[?version=][&v=etag]`: a picture's thumbnail,
/// a PDF's or an Office document's first page (with an office converter),
/// or a frame of a video (with ffmpeg), for the grid view (`files::thumbs`,
/// at most 256 px, JPEG or PNG), made on first view and kept per version.
/// 415 `FILES_NO_THUMBNAIL` for what has none (not a type this server makes
/// thumbnails of, too large, broken, encrypted); 503 `PREVIEW_BUSY` with
/// `Retry-After` while the office converter is busy (not yet: the browser
/// asks again); 404 for a folder or another user's file, as the content.
pub async fn thumb(
    Extension(session): Extension<SessionState>,
    services: AppServices,
    Path(id): Path<String>,
    Query(q): Query<FileThumbQuery>,
    headers: HeaderMap,
) -> Result<Response, AppError> {
    use crate::files::thumbs;
    let id = parse_id(&id)?;
    let version = q.version;
    let (f, v) = run(&services, &session, move |c| {
        let f = fdb::get(c, id)?;
        let vid = version.or(f.current_version_id).ok_or(FilesError::NotFound)?;
        Ok((f.clone(), fdb::version(c, id, vid)?))
    })
    .await?;
    let no_thumb = || status(StatusCode::UNSUPPORTED_MEDIA_TYPE, codes::NO_THUMBNAIL, "This file has no thumbnail");
    let office = services.office_preview.clone();
    if f.is_folder() || !thumbs::may_have(kinds::kind_of(&f.name, &f.mime), &f.mime, &f.name, office.as_deref()) {
        return Err(no_thumb());
    }
    let etag = format!("t-{}", v.sha256);
    let lasting = q.version.is_none() && q.v.as_deref() == Some(f.etag.as_str());
    let cache = HeaderValue::from_static(if lasting { "private, max-age=31536000, immutable" } else { "private, no-cache" });
    if let Some(inm) = headers.get(header::IF_NONE_MATCH).and_then(|v| v.to_str().ok())
        && etag_listed(inm, &etag, true)
    {
        let mut res = StatusCode::NOT_MODIFIED.into_response();
        let h = res.headers_mut();
        if let Some(e) = quoted(&etag) {
            h.insert(header::ETAG, e);
        }
        h.insert(header::CACHE_CONTROL, cache);
        return Ok(res);
    }
    let store = store_for(&services, &session).await?;
    let gate = services.db_pool_manager.gate().clone();
    let user_hash = session.user_hash.clone();
    let may_cache = move || crate::db::pool::valid_user_hash(&user_hash) && !gate.is_deleted(&user_hash);
    let maker = thumbs::Maker { user: &session.user_hash, office: office.as_deref(), may_cache: &may_cache };
    let made = match thumbs::thumbnail(&maker, thumbs::Source::File(&store.blob_path(&v.sha256)), &f.mime, &f.name, &store.thumb_path(&v.sha256)).await {
        Ok(made) => made,
        Err(e) if thumbs::is_busy(&e) => return Ok(thumb_busy()),
        Err(e) => {
            tracing::error!(file = id, error = %e, "Files: a thumbnail could not be made");
            return Err(AppError::InternalError("The thumbnail could not be made".into()));
        }
    };
    let Some(t) = made else { return Err(no_thumb()) };
    let mut res = Response::new(Body::from(t.bytes));
    let h = res.headers_mut();
    h.insert(header::CONTENT_TYPE, HeaderValue::from_static(t.mime));
    if let Some(e) = quoted(&etag) {
        h.insert(header::ETAG, e);
    }
    h.insert(header::CACHE_CONTROL, cache);
    super::untrusted::harden(h);
    Ok(res)
}

/// The etag in an `If-Match` header (quotes and a weak `W/` taken off);
/// `Some("*")` for any.
fn if_match(headers: &HeaderMap) -> Option<String> {
    let raw = headers.get(header::IF_MATCH)?.to_str().ok()?.trim();
    let raw = raw.strip_prefix("W/").unwrap_or(raw);
    Some(raw.trim_matches('"').to_string()).filter(|s| !s.is_empty())
}

#[derive(Debug, Deserialize, Default)]
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts-export", ts(export))]
pub struct PutContentQuery {
    /// A note for the version ("before the review").
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub note: Option<String>,
    /// `web` (default), `android` or `editor`.
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub client: Option<String>,
    /// An editor's save after its own autosave (the version If-Match
    /// names): takes that version's place instead of adding one, when it is
    /// still current, an editor save under 10 minutes old, not pinned and no
    /// conflict's base (`files::db::replace_autosave`); otherwise a new
    /// version as usual.
    #[serde(default)]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub replace: Option<bool>,
}

/// Who made a version: `web` (default), `android`, or `editor` (a save
/// from the document editors in the web app, `OFFICE_EDITOR_URL`).
fn client_of(raw: Option<&str>) -> Result<String, AppError> {
    match raw.unwrap_or("web") {
        c @ ("web" | "android" | "editor") => Ok(c.to_string()),
        _ => Err(AppError::BadRequest("client is web, android or editor".into())),
    }
}

/// `PUT /api/files/{id}/content[?note=]`: a new version from the raw body.
/// `If-Match` (the etag the save is based on) is required (428 without it);
/// `*` saves over whatever is current. A save based on an older version is
/// kept as a version marked conflict and answered 412 with the current etag.
pub async fn put_content(
    Extension(session): Extension<SessionState>,
    services: AppServices,
    Path(id): Path<String>,
    Query(q): Query<PutContentQuery>,
    headers: HeaderMap,
    body: Body,
) -> Result<Response, AppError> {
    let id = parse_id(&id)?;
    let created_by = client_of(q.client.as_deref())?;
    let note = q.note.map(|n| n.chars().take(500).collect::<String>()).filter(|n| !n.trim().is_empty());
    let Some(expected) = if_match(&headers) else {
        return Err(status(StatusCode::PRECONDITION_REQUIRED, codes::IF_MATCH_REQUIRED, "Send If-Match with the etag the save is based on"));
    };
    let current = run(&services, &session, move |c| fdb::get_live(c, id)).await?;
    if current.is_folder() {
        return Err(files_error(FilesError::NotAFolder));
    }
    let quota = quota(&services, &session).await?;
    let used = run(&services, &session, |c| fdb::usage(c).map(|u| u.used)).await?;
    let store = store_for(&services, &session).await?;
    let replace = q.replace == Some(true) && created_by == "editor";
    // A save that may replace the current version may use its room too (the
    // transaction checks the quota exactly).
    let room = quota.map(|q| q.saturating_sub(used).saturating_add(if replace { current.size.max(0) as u64 } else { 0 })).unwrap_or(u64::MAX);
    let mut slot = upload_slot(&store)?;
    let staged = store::stage(&store, body.into_data_stream(), crate::files::max_upload_bytes(&services.config), room, &mut slot).await.map_err(stage_error)?;

    let content = NewContent { sha256: staged.sha256.clone(), size: staged.size, mime: current.mime.clone(), created_by, note, source: String::new() };
    save_version(&services, &session, VersionSave { id, staged, content, expected, quota, replace }).await
}

/// A staged blob as a new version of `id`, based on the version with etag
/// `expected` (`*`: whatever is current): the current one when that is
/// still it, else kept as a version marked conflict and answered 412 with
/// the current etag (`put_content`, image edits).
/// What [`save_version`] saves.
struct VersionSave {
    id: i64,
    staged: store::Staged,
    content: NewContent,
    expected: String,
    quota: Option<u64>,
    /// An editor autosave that may take the place of the previous one (S2).
    replace: bool,
}

async fn save_version(services: &AppServices, session: &SessionState, save: VersionSave) -> Result<Response, AppError> {
    let VersionSave { id, staged, content, expected, quota, replace } = save;
    let store = &store_for(services, session).await?;
    let lock = store::lock(&session.user_hash);
    let _held = lock.lock().await;
    place(store, staged).await?;
    let cipher = cipher(session);
    let sha = content.sha256.clone();
    let result = run(services, session, move |c| {
        fdb::tx(c, |c| {
            let f = fdb::get_live(c, id)?;
            // The etag is checked in the same transaction as the write.
            let conflict = expected != "*" && expected != f.etag;
            let now = crate::files::now();
            if replace && !conflict && expected != "*"
                && let Some(base) = f.current_version_id
                && let Some((f, v, gone)) = fdb::replace_autosave(c, id, base, &content, quota, now)?
            {
                return Ok((one(c, f, &cipher)?, v, false, gone));
            }
            let (f, v) = fdb::add_version(c, id, &content, if conflict { None } else { f.current_version_id }, conflict, quota, now)?;
            let base = if conflict { version_by_etag(c, id, &expected)? } else { None };
            if conflict && base.is_some() {
                c.execute("UPDATE file_versions SET base_version_id = ?2 WHERE id = ?1", rusqlite::params![v, base])?;
            }
            Ok((one(c, f, &cipher)?, v, conflict, Vec::new()))
        })
    })
    .await;
    let (f, v, conflict, gone) = match result {
        Ok(r) => r,
        Err(e) => {
            forget_unused_blob(services, session, store, &sha).await;
            return Err(e);
        }
    };
    if !gone.is_empty() {
        // The replaced autosave's bytes, when no other version uses them.
        let store = store.clone();
        let _ = tokio::task::spawn_blocking(move || store::remove_blobs(&store, &gone)).await;
    }
    drop(_held);
    services.db_pool_manager.stats().file_changed(&session.user_hash, false);
    publish(services, session, vec![f.parent_id.unwrap_or(0)], vec![id]).await;
    if conflict {
        let etag = quoted(&f.etag);
        let body = FileConflictResponse {
            error: FileConflictError {
                code: codes::CONFLICT.into(),
                message: "The file changed since this version; the save is kept as a conflict version".into(),
                status: 412,
                detail: Some(f.etag.clone()),
            },
            etag: f.etag.clone(),
            conflict_version_id: Some(v),
            file: f,
        };
        let mut res = (StatusCode::PRECONDITION_FAILED, Json(body)).into_response();
        if let Some(e) = etag {
            res.headers_mut().insert(header::ETAG, e);
        }
        return Ok(res);
    }
    let mut res = Json(&f).into_response();
    if let Some(e) = quoted(&f.etag) {
        res.headers_mut().insert(header::ETAG, e);
    }
    Ok(res)
}

// ---------------------------------------------------------------------------
// Quick edits of pictures (#107)
// ---------------------------------------------------------------------------

#[derive(Debug, Deserialize)]
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts-export", ts(export))]
pub struct ImageEditBody {
    /// The steps, in order (`crate::files::image_edit::ImageOp`).
    pub ops: Vec<image_edit::ImageOp>,
}

fn image_edit_error(e: image_edit::EditError) -> AppError {
    use image_edit::EditError;
    match e {
        EditError::Unsupported => status(StatusCode::UNSUPPORTED_MEDIA_TYPE, codes::IMAGE_UNSUPPORTED, "Not a picture this server can edit"),
        EditError::TooLarge => status(
            StatusCode::PAYLOAD_TOO_LARGE,
            codes::IMAGE_TOO_LARGE,
            format!("Pictures of at most {} megapixels can be edited", image_edit::MAX_PIXELS / 1_000_000),
        ),
        EditError::BadOps(m) => status(StatusCode::BAD_REQUEST, codes::IMAGE_BAD_OPS, m),
        EditError::Failed(m) => {
            tracing::warn!(error = %m, "Files: a picture could not be edited");
            status(StatusCode::UNPROCESSABLE_ENTITY, codes::IMAGE_FAILED, "The picture could not be edited")
        }
    }
}

/// Edit picture bytes (at most the upload limit) on the server.
async fn edit_picture(services: &AppServices, data: Vec<u8>, ops: Vec<image_edit::ImageOp>) -> Result<image_edit::Edited, AppError> {
    if data.len() as u64 > crate::files::max_upload_bytes(&services.config) {
        return Err(files_error(FilesError::TooLarge));
    }
    image_edit::edit_guarded(data, ops).await.map_err(image_edit_error)
}

/// `POST /api/files/{id}/image-edit` `{ops}` with `If-Match` (required,
/// 428 without): the picture of the version that etag names, rotated,
/// flipped, resized, cropped, drawn on or pixelated (#121) on the server
/// (EXIF orientation applied first), saved as a new version in the same format: 200 and the file, or
/// a conflict version and 412 when the file changed since (as
/// `put_content`). A format this server cannot write (GIF) is saved as PNG
/// next to the original instead: 201 and the new file. 412 without saving
/// when the etag names no version of the file.
pub async fn image_edit(
    Extension(session): Extension<SessionState>,
    services: AppServices,
    Path(id): Path<String>,
    headers: HeaderMap,
    Json(body): Json<ImageEditBody>,
) -> Result<Response, AppError> {
    let id = parse_id(&id)?;
    image_edit::check_ops(&body.ops).map_err(image_edit_error)?;
    let Some(expected) = if_match(&headers) else {
        return Err(status(StatusCode::PRECONDITION_REQUIRED, codes::IF_MATCH_REQUIRED, "Send If-Match with the etag the edit is based on"));
    };
    let wanted = expected.clone();
    let (current, base) = run(&services, &session, move |c| {
        let f = fdb::get_live(c, id)?;
        if f.is_folder() {
            return Err(FilesError::NotAFolder);
        }
        let base = match wanted.as_str() {
            "*" => f.current_version_id,
            etag => version_by_etag(c, id, etag)?,
        };
        let base = base.map(|v| fdb::version(c, id, v)).transpose()?;
        Ok((f, base))
    })
    .await?;
    let Some(base) = base else {
        let message = "The version the edit is based on is not this file's";
        return Err(status(StatusCode::PRECONDITION_FAILED, codes::CONFLICT, message).with_detail(current.etag));
    };
    if base.size as u64 > crate::files::max_upload_bytes(&services.config) {
        return Err(files_error(FilesError::TooLarge));
    }
    let store = store_for(&services, &session).await?;
    let data = tokio::fs::read(store.blob_path(&base.sha256)).await.map_err(|e| {
        tracing::error!(file = id, error = %e, "Files: a version's blob could not be read");
        AppError::InternalError("The file's content is missing".into())
    })?;
    let edited = edit_picture(&services, data, body.ops).await?;

    let quota = quota(&services, &session).await?;
    let used = run(&services, &session, |c| fdb::usage(c).map(|u| u.used)).await?;
    let room = quota.map(|q| q.saturating_sub(used)).unwrap_or(u64::MAX);
    let mut slot = upload_slot(&store)?;
    let (converted, mime, ext) = (edited.converted, edited.mime().to_string(), edited.extension());
    let staged = store::stage_bytes(&store, edited.bytes, crate::files::max_upload_bytes(&services.config), room, &mut slot).await.map_err(stage_error)?;
    if !converted {
        let content = NewContent { sha256: staged.sha256.clone(), size: staged.size, mime, created_by: "web".into(), note: None, source: String::new() };
        return save_version(&services, &session, VersionSave { id, staged, content, expected, quota, replace: false }).await;
    }

    // Next to the original, as the editors save a format they cannot write back.
    let name = image_edit::converted_name(&current.name, ext);
    let content = NewContent { sha256: staged.sha256.clone(), size: staged.size, mime, created_by: "web".into(), note: None, source: "editor".into() };
    let lock = store::lock(&session.user_hash);
    let held = lock.lock().await;
    place(&store, staged).await?;
    let cipher = cipher(&session);
    let parent = current.parent_id;
    let written = run(&services, &session, {
        let content = content.clone();
        move |c| {
            fdb::tx(c, |c| {
                let (f, _) = fdb::add_file(c, parent, &name, &content, OnExisting::Rename, quota, crate::files::now())?;
                one(c, f, &cipher)
            })
        }
    })
    .await;
    let f = match written {
        Ok(f) => f,
        Err(e) => {
            forget_unused_blob(&services, &session, &store, &content.sha256).await;
            return Err(e);
        }
    };
    drop(held);
    publish(&services, &session, vec![parent.unwrap_or(0)], vec![f.id]).await;
    Ok((StatusCode::CREATED, Json(f)).into_response())
}

/// The version an etag named (`<version id>-<sha prefix>`), if it is this file's.
fn version_by_etag(c: &Connection, file_id: i64, etag: &str) -> fdb::R<Option<i64>> {
    let Some(vid) = etag.split_once('-').and_then(|(v, _)| v.parse::<i64>().ok()) else { return Ok(None) };
    match fdb::version(c, file_id, vid) {
        Ok(v) if fdb::etag_for(v.id, &v.sha256) == etag => Ok(Some(v.id)),
        Ok(_) | Err(FilesError::NotFound) => Ok(None),
        Err(e) => Err(e),
    }
}

/// Move a staged upload into the blob store (under the user's lock).
pub(crate) async fn place(store: &Store, staged: store::Staged) -> Result<(), AppError> {
    let store = store.clone();
    tokio::task::spawn_blocking(move || staged.place(&store))
        .await
        .map_err(|e| AppError::InternalError(e.to_string()))?
        .map_err(|e| AppError::InternalError(format!("Files: could not store the upload: {e}")))
}

/// The rows were not written: a blob placed for them that no row uses goes
/// now (under the user's lock), not at the next sweep.
pub(crate) async fn forget_unused_blob(services: &AppServices, session: &SessionState, store: &Store, sha: &str) {
    let s = sha.to_string();
    let used = crate::db::pool::with_user_db(&services.db_pool_manager, &session.user_hash, move |c| {
        c.query_row("SELECT EXISTS (SELECT 1 FROM file_blobs WHERE sha256 = ?1)", [s], |r| r.get::<_, bool>(0)).map_err(|e| e.to_string())
    })
    .await
    .unwrap_or(true);
    if !used {
        store::remove_blobs(store, &[sha.to_string()]);
    }
}

// ---------------------------------------------------------------------------
// Upload
// ---------------------------------------------------------------------------

#[derive(Debug, Deserialize, Default)]
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts-export", ts(export))]
pub struct UploadQuery {
    /// The folder to upload into; absent: the top of My files.
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub parent: Option<i64>,
    /// A file of the same name there: `rename` (default: keep both),
    /// `version` (a new version of it) or `fail` (409).
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub conflict: Option<String>,
    /// `web` (default), `android` or `editor`.
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub client: Option<String>,
}

/// Bounds of an upload besides its files: the body limit is off for
/// `POST /api/files` so file parts can stream to disk, which would leave
/// the parser free to buffer part headers, a preamble or a text field of
/// any size. The body goes to the parser through [`form::Metered`], which
/// counts every byte, while the file parts count what they take; the rest
/// (headers, boundaries, text fields) may be [`form::MAX_OVERHEAD`] at most.
mod form {
    use std::pin::Pin;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed};
    use std::task::{Context, Poll};

    use axum::body::{Body, BodyDataStream, Bytes};
    use axum::http::StatusCode;
    use futures::Stream;

    use super::{AppError, codes, status};

    /// Parts (files, `path` and `folder` fields) in one request.
    pub const MAX_PARTS: usize = 1000;
    /// A text field (`path`, `folder`): [`crate::files::names::MAX_DEPTH`]
    /// levels of the longest name fit, with room for decomposed Unicode.
    pub const MAX_TEXT: usize = 16 * 1024;
    /// Everything but the file parts' bytes, in one request.
    pub const MAX_OVERHEAD: u64 = 4 * 1024 * 1024;
    /// The body is handed on in pieces this large at most, one per read of
    /// the parser (which otherwise takes all that has arrived at once), so
    /// what it holds besides the counted file bytes stays small.
    const PIECE: usize = 64 * 1024;
    /// What an error's `detail` repeats of a name or path, in bytes.
    const DETAIL: usize = 200;

    #[derive(Debug, Default)]
    pub struct Meter {
        read: AtomicU64,
        files: AtomicU64,
        over: AtomicBool,
    }

    impl Meter {
        pub fn file_bytes(&self, n: usize) {
            self.files.fetch_add(n as u64, Relaxed);
        }

        fn take(&self, n: usize) -> bool {
            let read = self.read.fetch_add(n as u64, Relaxed) + n as u64;
            let ok = read.saturating_sub(self.files.load(Relaxed)) <= MAX_OVERHEAD;
            if !ok {
                self.over.store(true, Relaxed);
            }
            ok
        }

        fn over(&self) -> bool {
            self.over.load(Relaxed)
        }
    }

    pub struct Metered {
        body: BodyDataStream,
        rest: Bytes,
        meter: Arc<Meter>,
        handed: bool,
    }

    impl Metered {
        pub fn new(body: Body, meter: Arc<Meter>) -> Self {
            Self { body: body.into_data_stream(), rest: Bytes::new(), meter, handed: false }
        }
    }

    impl Stream for Metered {
        type Item = Result<Bytes, std::io::Error>;

        fn poll_next(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Self::Item>> {
            let this = &mut *self;
            // The parser reads until it is told to wait: one piece per read.
            if this.handed {
                this.handed = false;
                cx.waker().wake_by_ref();
                return Poll::Pending;
            }
            if this.rest.is_empty() {
                match Pin::new(&mut this.body).poll_next(cx) {
                    Poll::Pending => return Poll::Pending,
                    Poll::Ready(None) => return Poll::Ready(None),
                    Poll::Ready(Some(Err(e))) => return Poll::Ready(Some(Err(std::io::Error::other(e)))),
                    Poll::Ready(Some(Ok(b))) => this.rest = b,
                }
            }
            let piece = this.rest.split_to(this.rest.len().min(PIECE));
            if !this.meter.take(piece.len()) {
                return Poll::Ready(Some(Err(std::io::Error::other("too much form data besides the files"))));
            }
            this.handed = true;
            Poll::Ready(Some(Ok(piece)))
        }
    }

    fn too_much() -> AppError {
        status(StatusCode::PAYLOAD_TOO_LARGE, codes::UPLOAD_FAILED, "Too much form data besides the files")
    }

    /// A parser error as the API's.
    pub fn error(meter: &Meter, e: multer::Error) -> AppError {
        if meter.over() {
            return too_much();
        }
        status(StatusCode::BAD_REQUEST, codes::UPLOAD_FAILED, format!("Invalid multipart data: {}", short(&e.to_string())))
    }

    /// A parser error in a file part (the stage's `Body` error).
    pub fn message(meter: &Meter, e: &multer::Error) -> String {
        if meter.over() { "too much form data besides the files".into() } else { short(&e.to_string()) }
    }

    /// A text field, read up to [`MAX_TEXT`].
    pub async fn text(field: &mut multer::Field<'_>, meter: &Meter) -> Result<String, AppError> {
        let mut buf = Vec::new();
        loop {
            match field.chunk().await {
                Ok(Some(chunk)) => {
                    if buf.len() + chunk.len() > MAX_TEXT {
                        return Err(status(StatusCode::BAD_REQUEST, codes::UPLOAD_FAILED, "A form field is too long"));
                    }
                    buf.extend_from_slice(&chunk);
                }
                Ok(None) => break,
                Err(e) => return Err(error(meter, e)),
            }
        }
        String::from_utf8(buf).map_err(|_| status(StatusCode::BAD_REQUEST, codes::UPLOAD_FAILED, "A form field is not UTF-8"))
    }

    /// `s` cut to a few hundred bytes for an error's `detail`.
    pub fn short(s: &str) -> String {
        if s.len() <= DETAIL {
            return s.to_string();
        }
        let mut cut = DETAIL;
        while !s.is_char_boundary(cut) {
            cut -= 1;
        }
        format!("{}…", &s[..cut])
    }
}

/// `POST /api/files?parent=&conflict=`: multipart upload of one or more
/// files, each streamed to disk (never held in memory) and checked against
/// `FILES_MAX_UPLOAD_MB` and the quota as it comes. A file field's name may
/// be a relative path (`Project/Specs/a.docx`), or a text field `path` right
/// before it gives one; missing folders are made in the same transaction
/// as the file. A text field `folder` makes an (empty) folder path. Each
/// file is written on its own: when one fails, those before it stay.
pub async fn upload(
    Extension(session): Extension<SessionState>,
    services: AppServices,
    Query(q): Query<UploadQuery>,
    headers: HeaderMap,
    body: Body,
) -> Result<Response, AppError> {
    let content_type = headers.get(header::CONTENT_TYPE).and_then(|v| v.to_str().ok()).unwrap_or_default();
    let boundary = multer::parse_boundary(content_type).map_err(|_| status(StatusCode::BAD_REQUEST, codes::UPLOAD_FAILED, "Not a multipart upload"))?;
    let meter = Arc::new(form::Meter::default());
    let mut multipart = multer::Multipart::new(form::Metered::new(body, meter.clone()), boundary);
    let on_existing = OnExisting::parse(q.conflict.as_deref()).ok_or_else(|| AppError::BadRequest("conflict is rename, version or fail".into()))?;
    let created_by = client_of(q.client.as_deref())?;
    let store = store_for(&services, &session).await?;
    let mut slot = upload_slot(&store)?;
    let quota = quota(&services, &session).await?;
    let max = crate::files::max_upload_bytes(&services.config);
    let parent = q.parent;
    run(&services, &session, move |c| fdb::live_folder(c, parent)).await?;
    let cipher = cipher(&session);

    let mut files: Vec<FileEntry> = Vec::new();
    let mut folders: Vec<FileEntry> = Vec::new();
    let mut touched: Vec<i64> = vec![parent.unwrap_or(0)];
    let mut pending_path: Option<String> = None;
    let mut outcome: Result<(), AppError> = Ok(());

    let mut parts = 0;
    loop {
        let mut field = match multipart.next_field().await {
            Ok(Some(f)) => f,
            Ok(None) => break,
            Err(e) => {
                outcome = Err(form::error(&meter, e));
                break;
            }
        };
        parts += 1;
        if parts > form::MAX_PARTS {
            outcome = Err(status(StatusCode::BAD_REQUEST, codes::UPLOAD_FAILED, format!("At most {} parts in one upload", form::MAX_PARTS)));
            break;
        }
        let field_name = field.name().unwrap_or_default().to_string();
        if field.file_name().is_none() {
            if !matches!(field_name.as_str(), "path" | "folder") {
                outcome = Err(status(StatusCode::BAD_REQUEST, codes::UPLOAD_FAILED, "Unknown form field").with_detail(form::short(&field_name)));
                break;
            }
            let text = match form::text(&mut field, &meter).await {
                Ok(t) => t,
                Err(e) => {
                    outcome = Err(e);
                    break;
                }
            };
            match field_name.as_str() {
                "path" => pending_path = Some(text),
                _ => {
                    let levels = match names::split_path(&text) {
                        Ok(l) => l,
                        Err(e) => {
                            outcome = Err(files_error(FilesError::BadName(e)));
                            break;
                        }
                    };
                    let now = crate::files::now();
                    let made = run(&services, &session, {
                        let cipher = cipher.clone();
                        move |c| {
                            fdb::tx(c, |c| {
                                let (_, made) = fdb::ensure_folders(c, parent, &levels, now)?;
                                made.into_iter().map(|id| one(c, fdb::get(c, id)?, &cipher)).collect::<fdb::R<Vec<_>>>()
                            })
                        }
                    })
                    .await;
                    match made {
                        Ok(made) => {
                            touched.extend(made.iter().map(|f| f.parent_id.unwrap_or(0)));
                            folders.extend(made);
                        }
                        Err(e) => {
                            outcome = Err(e);
                            break;
                        }
                    }
                }
            }
            continue;
        }

        let rel = pending_path.take().unwrap_or_else(|| field.file_name().unwrap_or_default().to_string());
        let mut levels = match names::split_path(&rel) {
            Ok(l) => l,
            Err(e) => {
                outcome = Err(files_error(FilesError::BadName(e)).with_detail(form::short(&rel)));
                break;
            }
        };
        let name = levels.pop().unwrap_or_default();
        let mime = kinds::mime_for(&name, field.content_type().map(|m| m.as_ref()));
        let used = match run(&services, &session, |c| fdb::usage(c).map(|u| u.used)).await {
            Ok(u) => u,
            Err(e) => {
                outcome = Err(e);
                break;
            }
        };
        let room = quota.map(|q| q.saturating_sub(used)).unwrap_or(u64::MAX);
        let counted = field.map(|r| match r {
            Ok(b) => {
                meter.file_bytes(b.len());
                Ok(b)
            }
            Err(e) => Err(form::message(&meter, &e)),
        });
        let staged = match store::stage(&store, counted, max, room, &mut slot).await {
            Ok(s) => s,
            Err(e) => {
                outcome = Err(stage_error(e).with_detail(form::short(&rel)));
                break;
            }
        };
        // A file the editor saved in another format (a .doc as .docx) is the editor's.
        let source = if created_by == "editor" { "editor" } else { "upload" };
        let content = NewContent { sha256: staged.sha256.clone(), size: staged.size, mime, created_by: created_by.clone(), note: None, source: source.into() };
        let lock = store::lock(&session.user_hash);
        let held = lock.lock().await;
        if let Err(e) = place(&store, staged).await {
            outcome = Err(e);
            break;
        }
        let now = crate::files::now();
        let written = run(&services, &session, {
            let (cipher, content) = (cipher.clone(), content.clone());
            move |c| {
                fdb::tx(c, |c| {
                    let (at, made) = fdb::ensure_folders(c, parent, &levels, now)?;
                    let (f, new) = fdb::add_file(c, at, &name, &content, on_existing, quota, now)?;
                    let made = made.into_iter().map(|id| one(c, fdb::get(c, id)?, &cipher)).collect::<fdb::R<Vec<_>>>()?;
                    Ok((one(c, f, &cipher)?, made, new))
                })
            }
        })
        .await;
        slot.settle();
        match written {
            Ok((f, made, new)) => {
                services.db_pool_manager.stats().file_uploaded(&session.user_hash, content.size, new);
                touched.push(f.parent_id.unwrap_or(0));
                touched.extend(made.iter().map(|m| m.parent_id.unwrap_or(0)));
                folders.extend(made);
                files.push(f);
            }
            Err(e) => {
                forget_unused_blob(&services, &session, &store, &content.sha256).await;
                outcome = Err(e.with_detail(form::short(&rel)));
                break;
            }
        }
        drop(held);
    }

    if !files.is_empty() || !folders.is_empty() {
        let ids = files.iter().chain(folders.iter()).map(|f| f.id).collect();
        publish(&services, &session, touched, ids).await;
    }
    outcome?;
    if files.is_empty() && folders.is_empty() {
        return Err(AppError::BadRequest("No files uploaded".into()));
    }
    Ok((StatusCode::CREATED, Json(FileUploadResponse { files, folders })).into_response())
}

// ---------------------------------------------------------------------------
// Save a mail attachment to Files
// ---------------------------------------------------------------------------

#[derive(Debug, Deserialize, Default)]
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts-export", ts(export))]
pub struct SaveToFilesBody {
    /// The folder; absent: *Saved from mail* at the top (made when missing).
    #[serde(default)]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub parent_id: Option<i64>,
    /// Another name; absent: the attachment's (made storable).
    #[serde(default)]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub name: Option<String>,
    /// A picture edited first (#107): the copy saved is the edit (as
    /// `POST /api/files/{id}/image-edit`; a GIF as `name.png`).
    #[serde(default)]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub image_ops: Option<Vec<image_edit::ImageOp>>,
}

/// `POST /api/messages/{folder}/{uid}/attachments/{id}/save-to-files`: the
/// attachment as a new file (a numbered name when the name is taken), with
/// a link back to the message and the message's tags. The same bytes saved
/// twice share one blob.
pub async fn save_attachment(
    Extension(session): Extension<SessionState>,
    services: AppServices,
    Path((folder_id, uid, attachment_id)): Path<(crate::folder_cipher::FolderId, u32, String)>,
    body: axum::body::Bytes,
) -> Result<Response, AppError> {
    if !services.config.files_enabled {
        return Err(status(StatusCode::NOT_FOUND, codes::DISABLED, "Files are not enabled on this server"));
    }
    let body: SaveToFilesBody = optional_json(&body)?;
    if let Some(ops) = &body.image_ops {
        image_edit::check_ops(ops).map_err(image_edit_error)?;
    }
    let folder = cipher(&session).decrypt(&folder_id)?;
    let (index, mut attachment) = super::messages::fetch_attachment(&session, &services.imap_client, &folder_id, uid, &attachment_id).await?;
    let fallback = format!("attachment_{index}");
    let mut name = match body.name.as_deref() {
        Some(n) => names::clean_name(n).map_err(|e| files_error(FilesError::BadName(e)))?,
        None => names::sanitize(attachment.filename.as_deref().unwrap_or(&fallback), &fallback),
    };
    let mut ct = super::messages::attachment_content_type(&attachment.content_type, Some(&name), &attachment.data);
    if let Some(ops) = body.image_ops {
        let edited = edit_picture(&services, std::mem::take(&mut attachment.data), ops).await?;
        if edited.converted {
            name = image_edit::converted_name(&name, edited.extension());
        }
        ct = edited.mime().to_string();
        attachment.data = edited.bytes;
    }
    let mime = kinds::mime_for(&name, Some(&ct));
    let saved = Saved { parent: body.parent_id, name, mime, source: format!("attachment:{folder}/{uid}/{index}"), default_folder: Some(SAVED_FROM_MAIL), tags_of: Some((uid, folder)) };
    save_copy(&services, &session, saved, attachment.data).await
}

// ---------------------------------------------------------------------------
// Save a picture in a mail's text to Files
// ---------------------------------------------------------------------------

/// The largest request body of [`save_body_image`]: a `data:` picture of
/// [`crate::image_proxy::MAX_BYTES`] in base64, and the rest of the JSON.
pub const BODY_IMAGE_REQUEST_LIMIT: usize = crate::image_proxy::MAX_BYTES / 3 * 4 + 64 * 1024;

#[derive(Debug, Deserialize)]
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts-export", ts(export))]
pub struct SaveBodyImageBody {
    /// The picture's address as the message shows it: a remote picture's
    /// image proxy address (`.../api/img/...`), or a `data:image/...;base64,`
    /// URI the sender wrote into the mail. (Inline `cid:` pictures are
    /// attachments: `.../attachments/{id}/save-to-files`.)
    pub src: String,
    /// The folder; absent: *Saved from mail* at the top (made when missing).
    #[serde(default)]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub parent_id: Option<i64>,
    /// Another name; absent: the picture's (from its address, else `image.<ext>`).
    #[serde(default)]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub name: Option<String>,
}

/// `POST /api/messages/{folder}/{uid}/images/save-to-files`: a picture in
/// the message's text as a new file, linked back to the message and with
/// its tags, like an attachment. A remote picture comes through the image
/// proxy (its signed address, for this user only), so its guards hold: public
/// addresses only, image types, at most [`crate::image_proxy::MAX_BYTES`],
/// and its cache. Nothing else is fetched.
pub async fn save_body_image(
    Extension(session): Extension<SessionState>,
    services: AppServices,
    Path((folder_id, uid)): Path<(crate::folder_cipher::FolderId, u32)>,
    Json(body): Json<SaveBodyImageBody>,
) -> Result<Response, AppError> {
    if !services.config.files_enabled {
        return Err(status(StatusCode::NOT_FOUND, codes::DISABLED, "Files are not enabled on this server"));
    }
    let folder = cipher(&session).decrypt(&folder_id)?;
    let picture = body_image(&session.user_hash, &body.src).await?;
    let name = match body.name.as_deref() {
        Some(n) => names::clean_name(n).map_err(|e| files_error(FilesError::BadName(e)))?,
        None => names::sanitize(&picture.name, "image"),
    };
    let mime = kinds::mime_for(&name, Some(&picture.content_type));
    let source = format!("attachment:{folder}/{uid}/image");
    let saved = Saved { parent: body.parent_id, name, mime, source, default_folder: Some(SAVED_FROM_MAIL), tags_of: Some((uid, folder)) };
    save_copy(&services, &session, saved, picture.data).await
}

/// A picture of a mail's text, with its type and a name for it.
struct BodyImage {
    data: Vec<u8>,
    content_type: String,
    name: String,
}

fn image_unavailable(status_code: StatusCode, message: &str) -> AppError {
    status(status_code, codes::IMAGE_UNAVAILABLE, message.to_string())
}

/// The picture at `src` ([`SaveBodyImageBody::src`]).
async fn body_image(user_hash: &str, src: &str) -> Result<BodyImage, AppError> {
    let src = src.trim();
    if src.get(..5).is_some_and(|p| p.eq_ignore_ascii_case("data:")) {
        return data_image(&src[5..]);
    }
    let Some((_, path)) = src.split_once("/api/img/") else {
        return Err(AppError::BadRequest("Only pictures shown through this server or embedded in the mail can be saved".into()));
    };
    let path = path.split(['?', '#']).next().unwrap_or("");
    let parts: Vec<&str> = path.split('/').collect();
    let [user, exp, sig, u] = parts.as_slice() else {
        return Err(image_unavailable(StatusCode::NOT_FOUND, "Not an image proxy address"));
    };
    // Signed for this user only (the address is in the user's own mail).
    if *user != user_hash {
        return Err(image_unavailable(StatusCode::NOT_FOUND, "Not an image proxy address"));
    }
    let proxy = crate::image_proxy::global().ok_or_else(|| image_unavailable(StatusCode::NOT_FOUND, "The image proxy is not enabled"))?;
    let exp: i64 = exp.parse().map_err(|_| image_unavailable(StatusCode::NOT_FOUND, "Not an image proxy address"))?;
    let url = crate::link_proxy::verify(proxy.secret(), u, exp, sig, user)
        .map_err(|_| image_unavailable(StatusCode::NOT_FOUND, "The picture's address has expired; open the message again"))?;
    let (data, content_type) = proxy.get(user_hash, &url).await.map_err(|e| {
        tracing::debug!(error = %e, "Files: a picture of a mail could not be loaded");
        image_unavailable(StatusCode::BAD_GATEWAY, "The picture could not be loaded")
    })?;
    let name = super::image_proxy::filename_from_url(&url, &content_type);
    Ok(BodyImage { data, content_type, name })
}

/// A `data:` URI's picture (`rest` is what follows `data:`): base64, a
/// raster type by its bytes (never SVG, which can carry script), at most
/// [`crate::image_proxy::MAX_BYTES`].
fn data_image(rest: &str) -> Result<BodyImage, AppError> {
    use base64::Engine;
    let not_a_picture = || status(StatusCode::UNSUPPORTED_MEDIA_TYPE, codes::IMAGE_UNSUPPORTED, "Not a picture");
    let too_large = || status(StatusCode::PAYLOAD_TOO_LARGE, codes::TOO_LARGE, "The picture is too large");
    let (meta, payload) = rest.split_once(',').ok_or_else(not_a_picture)?;
    let meta = meta.to_ascii_lowercase();
    if !meta.starts_with("image/") || !meta.ends_with(";base64") {
        return Err(not_a_picture());
    }
    let max = crate::image_proxy::MAX_BYTES;
    let clean: String = payload.chars().filter(|c| !c.is_ascii_whitespace()).collect();
    let clean = clean.trim_end_matches('=');
    if clean.len() / 4 * 3 > max {
        return Err(too_large());
    }
    let data = base64::engine::general_purpose::STANDARD_NO_PAD.decode(clean).map_err(|_| not_a_picture())?;
    if data.len() > max {
        return Err(too_large());
    }
    let content_type = crate::image_proxy::sniff_image_type(&data).ok_or_else(not_a_picture)?.to_string();
    let name = format!("image.{}", super::messages::inline_image::extension_for(&content_type));
    Ok(BodyImage { data, content_type, name })
}

/// A copy to keep in Files ([`save_copy`]).
struct Saved {
    /// The folder; `None`: `default_folder` at the top (made when missing),
    /// or the top itself without one.
    parent: Option<i64>,
    name: String,
    mime: String,
    /// The link back (`attachment:...`, `chat:...`).
    source: String,
    default_folder: Option<&'static str>,
    /// The message (UID, folder) whose tags the file gets.
    tags_of: Option<(u32, String)>,
}

/// Store `data` as a new file (a numbered name when the name is taken)
/// within the quota; the same bytes saved twice share one blob. Answers
/// 201 with the file.
async fn save_copy(services: &AppServices, session: &SessionState, saved: Saved, data: Vec<u8>) -> Result<Response, AppError> {
    save_copy_as(services, session, saved, data, "web".into()).await
}

/// A new file an AI agent writes (MCP `create_text_file`) in `parent`: a
/// numbered name when the name is taken (never a new version of a file
/// that is there), within the quota; its version is by `created_by`
/// (`mcp:<token>`). Answers 201 with the file.
pub(crate) async fn save_agent_file(
    services: &AppServices,
    session: &SessionState,
    parent: Option<i64>,
    name: &str,
    mime: String,
    data: Vec<u8>,
    created_by: String,
) -> Result<Response, AppError> {
    let name = names::clean_name(name).map_err(|e| files_error(FilesError::BadName(e)))?;
    // A missing or trashed folder before anything is stored.
    run(services, session, move |c| fdb::live_folder(c, parent)).await?;
    let saved = Saved { parent, name, mime, source: "upload".into(), default_folder: None, tags_of: None };
    save_copy_as(services, session, saved, data, created_by).await
}

/// The user's quota and the room it leaves now (`u64::MAX`: no quota).
async fn quota_and_room(services: &AppServices, session: &SessionState) -> Result<(Option<u64>, u64), AppError> {
    let quota = quota(services, session).await?;
    let used = run(services, session, |c| fdb::usage(c).map(|u| u.used)).await?;
    Ok((quota, quota.map(|q| q.saturating_sub(used)).unwrap_or(u64::MAX)))
}

async fn save_copy_as(services: &AppServices, session: &SessionState, saved: Saved, data: Vec<u8>, created_by: String) -> Result<Response, AppError> {
    let store = store_for(services, session).await?;
    let (quota, room) = quota_and_room(services, session).await?;
    let mut slot = upload_slot(&store)?;
    let staged = store::stage_bytes(&store, data, crate::files::max_upload_bytes(&services.config), room, &mut slot).await.map_err(stage_error)?;
    save_staged(services, session, &store, saved, staged, quota, created_by).await
}

/// A staged blob as a new file ([`save_copy_as`], [`save_streamed`]): the
/// rows written under the user's lock, the quota checked exactly there.
async fn save_staged(
    services: &AppServices,
    session: &SessionState,
    store: &Store,
    saved: Saved,
    staged: store::Staged,
    quota: Option<u64>,
    created_by: String,
) -> Result<Response, AppError> {
    let Saved { parent, name, mime, source, default_folder, tags_of } = saved;
    let has_default = default_folder.is_some();
    let content = NewContent { sha256: staged.sha256.clone(), size: staged.size, mime, created_by, note: None, source };

    let lock = store::lock(&session.user_hash);
    let held = lock.lock().await;
    place(store, staged).await?;
    let cipher = cipher(session);
    let now = crate::files::now();
    let written = run(services, session, {
        let content = content.clone();
        move |c| {
            fdb::tx(c, |c| {
                let parent = match (parent, default_folder) {
                    (Some(p), _) => Some(p),
                    (None, Some(d)) => fdb::ensure_folders(c, None, &[d.to_string()], now)?.0,
                    (None, None) => None,
                };
                let (f, _) = fdb::add_file(c, parent, &name, &content, OnExisting::Rename, quota, now)?;
                // The message's tags become the file's own.
                if let Some((uid, folder)) = &tags_of {
                    let tags = crate::db::tags::get_message_tags(c, *uid, folder).map_err(FilesError::Db)?;
                    for t in tags {
                        fdb::set_tag(c, f.id, &t.id, true)?;
                    }
                }
                one(c, fdb::get(c, f.id)?, &cipher)
            })
        }
    })
    .await;
    let f = match written {
        Ok(f) => f,
        Err(e) => {
            forget_unused_blob(services, session, store, &content.sha256).await;
            return Err(e);
        }
    };
    drop(held);
    // The default folder may be new at the top.
    let mut folders = vec![f.parent_id.unwrap_or(0)];
    if parent.is_none() && has_default {
        folders.push(0);
    }
    publish(services, session, folders, vec![f.id]).await;
    Ok((StatusCode::CREATED, Json(f)).into_response())
}

/// An empty document to create.
#[derive(Debug, Deserialize)]
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts-export", ts(export))]
pub struct NewFileBody {
    /// `document` (.docx), `spreadsheet` (.xlsx) or `presentation` (.pptx).
    #[serde(rename = "type")]
    pub kind: String,
    /// `null` or absent: at the top of My files.
    #[serde(default)]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub parent_id: Option<i64>,
    /// The name; the type's extension is added unless it has it.
    pub name: String,
}

/// `POST /api/files/new`: an empty Word document, Excel workbook or
/// PowerPoint presentation ([`blank`]) in a folder, for *New* in Files to
/// open in its editor. A taken name gets a number, as with uploads; the
/// quota and the upload slots count as for an upload. Answers 201 with the
/// file.
pub async fn create_new(Extension(session): Extension<SessionState>, services: AppServices, Json(body): Json<NewFileBody>) -> Result<Response, AppError> {
    let kind = Blank::parse(&body.kind).ok_or_else(|| AppError::BadRequest("type is document, spreadsheet or presentation".into()))?;
    let name = names::clean_name(&kind.file_name(&body.name)).map_err(|e| files_error(FilesError::BadName(e)))?;
    let parent = body.parent_id;
    // A missing or trashed folder before anything is stored.
    run(&services, &session, move |c| fdb::live_folder(c, parent)).await?;
    let saved = Saved { parent, name, mime: kind.mime().to_string(), source: "new".into(), default_folder: None, tags_of: None };
    save_copy(&services, &session, saved, kind.bytes()).await
}

/// The default folder of *Save to Files* from a chat.
#[cfg_attr(not(feature = "matrix"), allow(dead_code))]
pub const SAVED_FROM_CHAT: &str = "Saved from chat";

/// A chat file to save.
#[cfg_attr(not(feature = "matrix"), allow(dead_code))]
#[derive(Debug, Deserialize)]
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts-export", ts(export))]
pub struct SaveChatFileBody {
    pub room_id: String,
    pub event_id: String,
    /// The folder; absent: *Saved from chat* at the top (made when missing).
    #[serde(default)]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub parent_id: Option<i64>,
    /// Another name; absent: the file's (made storable).
    #[serde(default)]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub name: Option<String>,
}

/// `POST /api/files/sources/chat-files/save`: a file posted in one of the
/// user's chats (one they may see) as a new file, linked back to its
/// message (`source` `chat`). 404 without chat.
pub async fn save_chat_file(Extension(session): Extension<SessionState>, services: AppServices, Json(body): Json<SaveChatFileBody>) -> Result<Response, AppError> {
    #[cfg(feature = "matrix")]
    {
        let file = super::chat_media::chat_file(&session.user_hash, &body.room_id, &body.event_id).await?;
        let name = match body.name.as_deref() {
            Some(n) => names::clean_name(n).map_err(|e| files_error(FilesError::BadName(e)))?,
            None => names::sanitize(&file.name, "file"),
        };
        let mime = kinds::mime_for(&name, Some(&file.mime));
        let source = chat_source(file.account.as_str(), &body.room_id, &body.event_id);
        let saved = Saved { parent: body.parent_id, name, mime, source, default_folder: Some(SAVED_FROM_CHAT), tags_of: None };
        save_copy(&services, &session, saved, file.data).await
    }
    #[cfg(not(feature = "matrix"))]
    {
        let _ = (session, services, body);
        Err(AppError::NotFound("Chat is not available on this server".into()))
    }
}

/// Where *Save to Files* puts a file from Immich when no folder is chosen.
pub const SAVED_FROM_IMMICH: &str = "Saved from Immich";

/// A file from elsewhere (an Immich photo, `crate::immich`) saved as a new
/// file: `name` as the user typed it, else `fallback` made storable; with
/// `image_ops` the picture as edited (a GIF as PNG). `default_folder` at the
/// top when no folder is chosen. Answers 201 with the file.
pub(crate) struct FromElsewhere {
    pub parent: Option<i64>,
    /// As the user typed it; `None`: `fallback` made storable.
    pub name: Option<String>,
    pub fallback: String,
    /// The type the source gives.
    pub sent_mime: String,
    pub image_ops: Option<Vec<image_edit::ImageOp>>,
    /// The link back (`immich:<asset id>`).
    pub source: String,
    pub default_folder: &'static str,
}

pub(crate) async fn save_from_elsewhere(services: &AppServices, session: &SessionState, what: FromElsewhere, mut data: Vec<u8>) -> Result<Response, AppError> {
    let FromElsewhere { parent, name, fallback, sent_mime, image_ops, source, default_folder } = what;
    let sent_mime = sent_mime.as_str();
    let fallback = fallback.as_str();
    let mut name = match name.as_deref() {
        Some(n) => names::clean_name(n).map_err(|e| files_error(FilesError::BadName(e)))?,
        None => names::sanitize(fallback, "file"),
    };
    let mut mime = kinds::mime_for(&name, Some(sent_mime).filter(|m| !m.is_empty()));
    if let Some(ops) = image_ops {
        let edited = edit_picture(services, std::mem::take(&mut data), ops).await?;
        if edited.converted {
            name = image_edit::converted_name(&name, edited.extension());
        }
        mime = kinds::mime_for(&name, Some(edited.mime()));
        data = edited.bytes;
    }
    let saved = Saved { parent, name, mime, source, default_folder: Some(default_folder), tags_of: None };
    save_copy(services, session, saved, data).await
}

/// A file from elsewhere checked before its bytes are fetched
/// ([`check_incoming`]), to save as it streams in ([`save_streamed`]).
pub(crate) struct Incoming {
    store: Store,
    saved: Saved,
    quota: Option<u64>,
    room: u64,
}

/// Before a file from elsewhere is fetched (an Immich original): its name,
/// the folder chosen (there, not in the trash), and whether `size` (what
/// the source says; 0: not known) fits the upload limit and what the quota
/// leaves. A file that cannot be kept is refused here, before a byte of it
/// is read. `what.image_ops` is not used (edits are made in memory, with
/// [`save_from_elsewhere`]).
pub(crate) async fn check_incoming(services: &AppServices, session: &SessionState, what: FromElsewhere, size: u64) -> Result<Incoming, AppError> {
    let FromElsewhere { parent, name, fallback, sent_mime, image_ops: _, source, default_folder } = what;
    let name = match name.as_deref() {
        Some(n) => names::clean_name(n).map_err(|e| files_error(FilesError::BadName(e)))?,
        None => names::sanitize(&fallback, "file"),
    };
    let mime = kinds::mime_for(&name, Some(sent_mime.as_str()).filter(|m| !m.is_empty()));
    run(services, session, move |c| fdb::live_folder(c, parent)).await?;
    if size > crate::files::max_upload_bytes(&services.config) {
        return Err(files_error(FilesError::TooLarge));
    }
    let store = store_for(services, session).await?;
    let (quota, room) = quota_and_room(services, session).await?;
    if size > room {
        return Err(files_error(FilesError::OverQuota));
    }
    let saved = Saved { parent, name, mime, source, default_folder: Some(default_folder), tags_of: None };
    Ok(Incoming { store, saved, quota, room })
}

/// Save a file checked with [`check_incoming`] as its `body` streams in:
/// staged in the store's `tmp/` a chunk at a time (never the whole file in
/// memory), stopped at the upload limit or what the quota leaves. A body
/// that breaks off is `broke`'s error. Answers 201 with the file.
pub(crate) async fn save_streamed<S, E>(services: &AppServices, session: &SessionState, incoming: Incoming, body: S, broke: impl FnOnce(String) -> AppError) -> Result<Response, AppError>
where
    S: futures::Stream<Item = Result<axum::body::Bytes, E>> + Unpin,
    E: std::fmt::Display,
{
    let Incoming { store, saved, quota, room } = incoming;
    let mut slot = upload_slot(&store)?;
    let staged = match store::stage(&store, body, crate::files::max_upload_bytes(&services.config), room, &mut slot).await {
        Ok(s) => s,
        Err(StageError::Body(e)) => return Err(broke(e)),
        Err(e) => return Err(stage_error(e)),
    };
    save_staged(services, session, &store, saved, staged, quota, "web".into()).await
}

/// A file over the upload limit (`FILES_TOO_LARGE`).
pub(crate) fn too_large() -> AppError {
    files_error(FilesError::TooLarge)
}

/// The steps of a quick edit, checked before anything is fetched.
pub(crate) fn check_image_ops(ops: &[image_edit::ImageOp]) -> Result<(), AppError> {
    image_edit::check_ops(ops).map_err(image_edit_error)
}

/// The link back of a file saved from a chat.
#[cfg_attr(not(feature = "matrix"), allow(dead_code))]
fn chat_source(account: &str, room: &str, event: &str) -> String {
    format!("chat:{account}/{room}/{event}")
}

// ---------------------------------------------------------------------------
// Virtual places: mail attachments, chat files
// ---------------------------------------------------------------------------

#[derive(Debug, Deserialize, Default)]
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts-export", ts(export))]
pub struct MailAttachmentsQuery {
    /// The search syntax (`crate::files::query`): words in the name, `type:`,
    /// `from:`, `tag:` (the message's), `in:` (mail folder), sizes, dates.
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub q: Option<String>,
    /// `docs`, `sheets`, `slides`, `pdf`, `images`, `other`.
    #[serde(rename = "type")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub file_type: Option<String>,
    /// Part of the sender's name or address.
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub from: Option<String>,
    /// A connected account's name (mail fetched from it).
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub account: Option<String>,
    /// Dates as in search (`2026-12-01`, `2026-12`, `last-week`).
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub after: Option<String>,
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub before: Option<String>,
    /// `message`: grouped by message (`groups`); else a flat list (`items`).
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub group: Option<String>,
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub offset: Option<u32>,
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub limit: Option<u32>,
}

/// One attachment of a cached message.
#[derive(Debug, Clone, Serialize)]
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts-export", ts(export))]
pub struct MailAttachmentItem {
    pub folder_id: String,
    pub uid: u32,
    /// As the message routes take it (`.../attachments/{attachment_id}`).
    pub attachment_id: String,
    pub filename: String,
    pub content_type: String,
    pub size: u64,
    pub file_type: String,
    /// The message's date, seconds.
    pub date: i64,
    pub subject: String,
    pub from_name: String,
    pub from_address: String,
    /// The connected account it was fetched from, if any.
    pub account: Option<String>,
    /// The message's tags (inherited; changed by tagging the message).
    pub tags: Vec<MessageTag>,
}

#[derive(Debug, Serialize)]
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts-export", ts(export))]
pub struct MailAttachmentGroup {
    pub folder_id: String,
    pub uid: u32,
    pub date: i64,
    pub subject: String,
    pub from_name: String,
    pub from_address: String,
    pub account: Option<String>,
    pub tags: Vec<MessageTag>,
    pub attachments: Vec<MailAttachmentItem>,
}

#[derive(Debug, Serialize)]
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts-export", ts(export))]
pub struct MailAttachmentsResponse {
    /// Flat list (without `group=message`).
    pub items: Vec<MailAttachmentItem>,
    /// By message (with `group=message`), newest first.
    pub groups: Vec<MailAttachmentGroup>,
    /// Pass as `offset` for the next page; `null` at the end.
    pub next_offset: Option<u32>,
}

#[derive(Deserialize)]
struct AttMeta {
    id: String,
    filename: Option<String>,
    #[serde(default)]
    content_type: String,
    #[serde(default)]
    size: u64,
    #[serde(default)]
    inline: bool,
}

/// Messages looked at per request at most (newest first).
const MAIL_SCAN: i64 = 20_000;

fn mail_attachments(conn: &Connection, cipher: &FolderCipher, q: &MailAttachmentsQuery) -> fdb::R<MailAttachmentsResponse> {
    let mut parsed = query::parse(q.q.as_deref().unwrap_or_default());
    if let Some(t) = q.file_type.as_deref().filter(|t| !t.is_empty() && *t != "all") {
        parsed.kinds.push(kinds::parse_kind(t).unwrap_or("none"));
    }
    if let Some(f) = q.from.as_deref().filter(|f| !f.is_empty()) {
        parsed.from = Some(f.to_lowercase());
    }
    if let Some(a) = q.after.as_deref().and_then(crate::routes::search::parse_date_start) {
        parsed.after = Some(a);
    }
    if let Some(b) = q.before.as_deref().and_then(crate::routes::search::parse_date_start) {
        parsed.before = Some(b);
    }
    let (offset, limit) = (q.offset.unwrap_or(0) as usize, q.limit.unwrap_or(100).clamp(1, MAX_LIMIT) as usize);
    let source = crate::fetch::source::SHOWN_SOURCE_SQL;
    let sql = format!(
        "SELECT folder, uid, attachments_json, date_epoch, subject, from_name, from_address, flags, {source}
         FROM messages
         WHERE has_attachments = 1 AND attachments_json IS NOT NULL AND attachments_json != '[]' AND {}
           AND (?2 IS NULL OR date_epoch >= ?2) AND (?3 IS NULL OR date_epoch < ?3)
         ORDER BY date_epoch DESC, uid DESC LIMIT ?1",
        crate::folder_kind::sql_not_excluded(conn, "folder")
    );
    type Row = (String, u32, String, i64, String, String, String, String, Option<String>);
    let mut stmt = conn.prepare(&sql)?;
    let rows: Vec<Row> = stmt
        .query_map(rusqlite::params![MAIL_SCAN, parsed.after, parsed.before], |r| {
            Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?, r.get(6)?, r.get::<_, Option<String>>(7)?.unwrap_or_default(), r.get(8)?))
        })?
        .collect::<rusqlite::Result<_>>()?;
    let account = q.account.as_deref().filter(|a| !a.is_empty());
    let tag_filter = !parsed.tags.is_empty() || !parsed.not_tags.is_empty();
    let mut out: Vec<MailAttachmentItem> = Vec::new();
    let mut skipped = 0usize;
    let mut more = false;
    'messages: for (folder, uid, json, date, subject, from_name, from_address, flags, acct) in rows {
        if account.is_some_and(|a| acct.as_deref() != Some(a)) {
            continue;
        }
        let Ok(atts) = serde_json::from_str::<Vec<AttMeta>>(&json) else { continue };
        let tags = if tag_filter || !atts.is_empty() {
            crate::db::tags::get_tags_for_messages(conn, &[(uid, folder.as_str(), flags.as_str())])
                .map_err(FilesError::Db)?
                .remove(&(uid, folder.clone()))
                .unwrap_or_default()
        } else {
            Vec::new()
        };
        let sender = format!("{from_name} <{from_address}>");
        let folder_lower = folder.to_lowercase();
        let folder_id = cipher.encrypt(&folder).as_str().to_string();
        for a in atts {
            if a.inline || a.content_type.eq_ignore_ascii_case("application/pgp-signature") {
                continue;
            }
            let filename = a.filename.unwrap_or_else(|| format!("attachment_{}", a.id));
            if kinds::is_mail_part(&filename, &a.content_type) {
                continue;
            }
            let hit = parsed.matches(&query::Candidate {
                name: &filename,
                mime: &a.content_type,
                size: a.size,
                time: date,
                folder: false,
                path: &folder_lower,
                tags: &tags,
                from: Some(&sender),
            });
            if !hit {
                continue;
            }
            if skipped < offset {
                skipped += 1;
                continue;
            }
            if out.len() == limit {
                more = true;
                break 'messages;
            }
            out.push(MailAttachmentItem {
                folder_id: folder_id.clone(),
                uid,
                attachment_id: a.id,
                file_type: kinds::kind_of(&filename, &a.content_type).to_string(),
                filename,
                content_type: a.content_type,
                size: a.size,
                date,
                subject: subject.clone(),
                from_name: from_name.clone(),
                from_address: from_address.clone(),
                account: acct.clone(),
                tags: tags.clone(),
            });
        }
    }
    let next_offset = more.then_some((offset + out.len()) as u32);
    if q.group.as_deref() != Some("message") {
        return Ok(MailAttachmentsResponse { items: out, groups: Vec::new(), next_offset });
    }
    let mut groups: Vec<MailAttachmentGroup> = Vec::new();
    for item in out {
        match groups.last_mut() {
            Some(g) if g.folder_id == item.folder_id && g.uid == item.uid => g.attachments.push(item),
            _ => groups.push(MailAttachmentGroup {
                folder_id: item.folder_id.clone(),
                uid: item.uid,
                date: item.date,
                subject: item.subject.clone(),
                from_name: item.from_name.clone(),
                from_address: item.from_address.clone(),
                account: item.account.clone(),
                tags: item.tags.clone(),
                attachments: vec![item],
            }),
        }
    }
    Ok(MailAttachmentsResponse { items: Vec::new(), groups, next_offset })
}

/// `GET /api/files/sources/mail-attachments`: the attachments of cached
/// messages (newest first), read-only, without mail machinery. Messages
/// whose body is not cached yet are not listed.
pub async fn list_mail_attachments(Extension(session): Extension<SessionState>, services: AppServices, Query(q): Query<MailAttachmentsQuery>) -> Result<Response, AppError> {
    let cipher = cipher(&session);
    let resp = run(&services, &session, move |c| mail_attachments(c, &cipher, &q)).await?;
    Ok(Json(resp).into_response())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn attachment_sources_link_back() {
        let cipher = FolderCipher::new(&[7u8; 32]);
        let (kind, msg) = source_parts("attachment:Projects/Harbor/42/1", &cipher);
        assert_eq!(kind, "attachment");
        let msg = msg.unwrap();
        assert_eq!((msg.uid, msg.attachment_id.as_str()), (42, "1"));
        assert_eq!(cipher.decrypt(&crate::folder_cipher::FolderId::from(msg.folder_id.as_str())).unwrap(), "Projects/Harbor");
        assert_eq!(source_parts("upload", &cipher), ("upload".to_string(), None));
        assert_eq!(source_parts("attachment:broken", &cipher).1, None);
    }

    #[test]
    fn chat_sources_link_back() {
        let src = chat_source("external", "!room:example.com", "$ab/cd+ef");
        assert_eq!(
            chat_source_parts(&src),
            Some(FileSourceChat { account: "external".into(), room_id: "!room:example.com".into(), event_id: "$ab/cd+ef".into() })
        );
        let cipher = FolderCipher::new(&[7u8; 32]);
        assert_eq!(source_parts(&src, &cipher), ("chat".to_string(), None));
        assert_eq!(chat_source_parts("chat:main/!room:example.com"), None);
        assert_eq!(chat_source_parts("attachment:INBOX/1/0"), None);
    }

    #[test]
    fn if_match_values() {
        let h = |v: &str| {
            let mut m = HeaderMap::new();
            m.insert(header::IF_MATCH, HeaderValue::from_str(v).unwrap());
            if_match(&m)
        };
        assert_eq!(h("\"3-abc\"").as_deref(), Some("3-abc"));
        assert_eq!(h("W/\"3-abc\"").as_deref(), Some("3-abc"));
        assert_eq!(h("*").as_deref(), Some("*"));
        assert_eq!(h("\"\""), None);
        assert_eq!(if_match(&HeaderMap::new()), None);
    }
}
